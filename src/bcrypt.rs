//! bcrypt, the password hash of PHP and Laravel (`$2y$`).
//!
//! It is Blowfish (B. Schneier, 1993) with the slow key setup of N. Provos and D. Mazières (1999).
//! The start values of Blowfish are the first digits of pi, so the program calculates them.

use std::fmt::Write;
use std::sync::LazyLock;

/// 18 words `P` and then 4 boxes `S` of 256 words.
type State = [u32; 18 + 4 * 256];

const ALPHABET: &[u8; 64] = b"./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

static PI: LazyLock<Box<State>> = LazyLock::new(|| {
    // The first word is the part before the point, and the last two take the rounding errors.
    const WORDS: usize = 1 + 18 + 4 * 256 + 2;
    let divide = |number: &mut [u32], by: u64| {
        let mut rest = 0;
        for word in number {
            let value = rest << 32 | u64::from(*word);
            *word = (value / by) as u32;
            rest = value % by;
        }
    };
    let mut pi = vec![0_u32; WORDS];
    // Machin: pi = 16 arctan(1/5) - 4 arctan(1/239), and arctan(1/x) = 1/x - 1/3x³ + 1/5x⁵ - …
    for (factor, x, subtract) in [(16, 5, false), (4, 239, true)] {
        let mut power = vec![0_u32; WORDS];
        power[0] = factor;
        divide(&mut power, x);
        for n in 0.. {
            if power.iter().all(|word| *word == 0) {
                break;
            }
            let mut term = power.clone();
            divide(&mut term, 2 * n + 1);
            let mut carry = 0;
            for (sum, word) in pi.iter_mut().zip(&term).rev() {
                let value = if (n % 2 == 1) == subtract {
                    i64::from(*sum) + i64::from(*word) + carry
                } else {
                    i64::from(*sum) - i64::from(*word) + carry
                };
                *sum = value as u32;
                carry = value >> 32;
            }
            divide(&mut power, x * x);
        }
    }
    let mut state = Box::new([0; 18 + 4 * 256]);
    state.copy_from_slice(&pi[1..WORDS - 2]);
    state
});

fn encrypt(state: &State, [mut left, mut right]: [u32; 2]) -> [u32; 2] {
    let (p, s) = state.split_at(18);
    let s: &[u32; 1024] = s.try_into().expect("four boxes");
    let mix = |x: u32| {
        let [a, b, c, d] = x.to_be_bytes().map(usize::from);
        (s[a].wrapping_add(s[256 + b]) ^ s[512 + c]).wrapping_add(s[768 + d])
    };
    for round in (0..16).step_by(2) {
        left ^= p[round];
        right ^= mix(left);
        right ^= p[round + 1];
        left ^= mix(right);
    }
    [right ^ p[17], left ^ p[16]]
}

/// Mixes the key (18 words) and the salt into the state.
fn expand(state: &mut State, key: &[u32; 18], salt: [u32; 4]) {
    for (word, key) in state.iter_mut().zip(key) {
        *word ^= key;
    }
    let mut block = [0, 0];
    for at in (0..state.len()).step_by(2) {
        block = encrypt(
            state,
            [block[0] ^ salt[at % 4], block[1] ^ salt[at % 4 + 1]],
        );
        state[at..at + 2].copy_from_slice(&block);
    }
}

fn words<const N: usize>(bytes: &[u8]) -> [u32; N] {
    let mut bytes = bytes.iter().cycle();
    std::array::from_fn(|_| {
        (0..4).fold(0, |word, _| {
            word << 8 | u32::from(*bytes.next().unwrap_or(&0))
        })
    })
}

fn hash_bytes(password: &[u8], salt: &[u8; 16], cost: u32) -> [u8; 23] {
    // PHP stops at a zero byte and uses 72 bytes at most.
    let end = password.iter().position(|byte| *byte == 0);
    let mut key = password[..end.unwrap_or(password.len())].to_vec();
    key.push(0);
    let key = words(&key);
    let salt_key: [u32; 18] = words(salt);
    let salt: [u32; 4] = words(salt);
    let mut state = **PI;
    expand(&mut state, &key, salt);
    for _ in 0..1_u64 << cost {
        expand(&mut state, &key, [0; 4]);
        expand(&mut state, &salt_key, [0; 4]);
    }
    let mut text: [u32; 6] = words(b"OrpheanBeholderScryDoubt");
    for block in text.as_chunks_mut::<2>().0 {
        for _ in 0..64 {
            *block = encrypt(&state, *block);
        }
    }
    let bytes = text.map(u32::to_be_bytes);
    std::array::from_fn(|at| bytes[at / 4][at % 4])
}

/// The base 64 of bcrypt, which has its own alphabet.
fn encode(bytes: &[u8], out: &mut String) {
    for part in bytes.chunks(3) {
        let bits = part
            .iter()
            .fold(0_u32, |bits, byte| bits << 8 | u32::from(*byte));
        let bits = bits << (8 * (3 - part.len()));
        for at in 0..=part.len() {
            out.push(ALPHABET[(bits >> (18 - 6 * at) & 63) as usize].into());
        }
    }
}

fn decode_salt(text: &[u8]) -> Option<[u8; 16]> {
    let mut bits = 0_u128;
    for byte in text {
        bits = bits << 6 | ALPHABET.iter().position(|letter| letter == byte)? as u128;
    }
    // 22 letters have 132 bits, and a salt has 128. The first 4 bits left the number already.
    let first = ALPHABET.iter().position(|letter| *letter == text[0])? as u128;
    Some((bits >> 4 | first >> 2 << 124).to_be_bytes())
}

/// `password_hash($password, PASSWORD_BCRYPT)`.
pub fn hash(password: &str, salt: &[u8; 16], cost: u32) -> String {
    let mut out = String::new();
    _ = write!(out, "$2y${cost:02}$");
    encode(salt, &mut out);
    encode(&hash_bytes(password.as_bytes(), salt, cost), &mut out);
    out
}

/// The cost of a hash, or nothing if it is not one of bcrypt.
pub fn cost(hash: &str) -> Option<u32> {
    let bytes = hash.as_bytes();
    let known = matches!(
        bytes,
        [b'$', b'2', b'a' | b'b' | b'y', b'$', _, _, b'$', ..]
    );
    let cost = hash.get(4..6)?.parse().ok()?;
    (known && bytes.len() == 60 && (4..=31).contains(&cost)).then_some(cost)
}

/// `password_verify($password, $hash)`.
pub fn verify(password: &str, hash: &str) -> bool {
    let bytes = hash.as_bytes();
    let (Some(cost), Some(salt)) = (cost(hash), bytes.get(7..29).and_then(decode_salt)) else {
        return false;
    };
    let mut expected = String::new();
    encode(&hash_bytes(password.as_bytes(), &salt, cost), &mut expected);
    // It compares all the letters, so the time does not tell where the first wrong one is.
    let pairs = expected.bytes().zip(&bytes[29..]);
    pairs.fold(0, |wrong, (a, b)| wrong | a ^ b) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_gives_the_tables_of_blowfish() {
        assert_eq!(PI[0], 0x243f_6a88);
        assert_eq!(PI[17], 0x8979_fb1b);
        assert_eq!(PI[18], 0xd131_0ba6);
        assert_eq!(PI[18 + 1023], 0x3ac3_72e6);
    }

    #[test]
    fn hashes_are_the_ones_of_other_programs() {
        // From the test values of jBCrypt and crypt_blowfish.
        for (password, hash) in [
            (
                "",
                "$2a$06$DCq7YPn5Rq63x1Lad4cll.TV4S6ytwfsfvkgY8jIucDrjc8deX1s.",
            ),
            (
                "abc",
                "$2a$06$If6bvum7DFjUnE9p2uDeDu0YHzrHM6tf.iqN8.yx.jNN1ILEf7h0i",
            ),
            (
                "U*U",
                "$2a$05$CCCCCCCCCCCCCCCCCCCCC.E5YPO9kmyuRGyh0XouQYb4YMJKvyOeW",
            ),
        ] {
            assert!(verify(password, hash), "{password}");
            assert!(!verify("other", hash));
        }
        let hash = hash("pässword", b"0123456789abcdef", 4);
        assert_eq!(cost(&hash), Some(4));
        assert!(verify("pässword", &hash));
        assert!(!verify("password", &hash));
        assert!(!verify("password", "plain"));
    }
}
