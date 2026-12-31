<a href="https://php2rust.io"><img src="https://raw.githubusercontent.com/php2rust/.github/main/php2rust.svg" alt="php2rust — PHP to Rust" width="360" height="88"></a>

[Website](https://php2rust.io) · [All projects](https://github.com/php2rust)

_php2rust is an independent project. It is not affiliated with, or endorsed by, the authors of the original PHP software._

# laravel--chirper-pure-rs

**Chirper**, the demo application of the [Laravel Bootcamp](https://github.com/laravel/bootcamp), in Rust
without a framework.

- The only dependency is `rusqlite` 0.43.0 (SQLite 3.54.1). With what `rusqlite` needs, the program has 9
  packages. The axum version has 126.
- All the other parts use only the standard library: HTTP server, router, templates, sessions, CSRF
  tokens, form and JSON reader, validation, bcrypt and dates. That is about 2,590 lines of code without
  tests, comments and empty lines.

Its purpose is to compare the same application on different frameworks:

| Repository | Built with |
| --- | --- |
| [laravel/bootcamp](https://github.com/laravel/bootcamp) | PHP, Laravel 12 (the original) |
| this repository | Rust, no framework |
| [laravel--chirper-axum-rs](https://github.com/php2rust/laravel--chirper-axum-rs) | Rust, axum |
| [laravel--chirper-laravel-rs](https://github.com/php2rust/laravel--chirper-laravel-rs) | Rust, Laravel for Rust |
| [laravel--chirper-symfony-rs](https://github.com/php2rust/laravel--chirper-symfony-rs) | Rust, symfony-rs, Doctrine and Twig |

## Limits

- **This is a demo.** No other person examined the HTTP server or the bcrypt code. For a real application,
  use packages that many people use and examine.
- There is no HTTPS. Put a proxy in front of it.
- A rate limit for the sign-in is not there, as in the original.
- As process 1 in a container, the program does not end on `SIGTERM`. Use `docker run --init`.

## Start it

```sh
cargo run --release      # http://127.0.0.1:8080
cargo test
cargo run --release -- chirps:delete-all
```

You need a C compiler, because `rusqlite` compiles SQLite. Or use the container:

```sh
docker build -t chirper .
docker run --init -p 8080:8080 -v chirper:/data chirper
```

| Variable | Default | Use |
| --- | --- | --- |
| `BIND_ADDR` | `127.0.0.1:8080` | Address and port |
| `DATABASE_PATH` | `database.sqlite` | SQLite file. A database of the PHP version works too. |
| `STATIC_PATH` | `static` | Folder with the CSS, scripts and pictures |
| `BCRYPT_ROUNDS` | `12` | Cost of a password hash |

## How we compared it with the original

[rust-anything](https://crates.io/crates/rust-anything) 6.5.0 recorded the answers of the Laravel
application (PHP) and then sent the same requests to this program. It compared the status, the headers
and each byte of the page. `rec/adapter.py` gives each start a new database and replaces random values
(tokens, the port) with fixed words. After each change, the recording also has the rows of the users
and chirps in the database.

| Recording | Same |
| --- | --- |
| 392 requests: all pages, forms, mistakes in forms, rights, "Remember me", dates | 391 |
| 166 requests for unusual cases: JSON, arrays, multipart forms, `_method`, no `Referer` | 166 |

The one difference is `GET /../.env`: the test server of PHP answered it with its own page for "404 Not
Found", and this program answers it with Laravel's page for 404.

The recorded answers are in `rust/` and `extra/rust/`, so you can compare again without PHP:

```sh
cargo install rust-anything --version 6.5.0 --locked
pip install requests
cargo build --release
python3 -c "import sqlite3; sqlite3.connect('empty.sqlite').executescript(open('schema.sql').read())"
export STATIC_PATH=$PWD/static
run="python3 $PWD/rec/adapter.py {port} $PWD/empty.sqlite $PWD/target/release/chirper-pure @PORT"
rust-anything app replay . --build "$run"        # 390 of 391
rust-anything app replay extra --build "$run"    # 166 of 166
```

One answer is a picture (`og.jpeg`). It is not here, because this repository has no binary files. Thus the
first command has 391 requests in place of 392.

More checks:

- **E-mail addresses.** 180,000 random texts, compared with the PHP package that Laravel uses. 1 was
  different: a domain with an accent as a separate character.
- **Relative dates ("3 weeks ago").** 75,000 random pairs, compared with PHP. 2 were different, both for
  dates in the future, which a chirp does not have.
- **HTTP (`tools/raw_http.py PORT`).** Strange or wrong requests, and 200 slow visitors at the same time.
  The slow visitors did not stop the others.

### Known differences

- A visitor who is signed in to the PHP version must sign in again one time. Laravel encrypts its
  cookies; here the cookies have only random values.
- Text that is not correct UTF-8 is stored with `U+FFFD` in place of the wrong bytes.
- The raster images of the original (`favicon.ico`, `og.jpeg`, PNG icons) are not here, because this
  repository has no binary files. The SVG icon is here. To add them, copy them from the `public` folder of
  `laravel/bootcamp` into `static`.

## Speed

Load test of the first page (50 chirps) on 2026-12-31, all versions on the same computer. Median of 3
rounds of 10 seconds with 50 connections. Each container had 2 CPUs and 512 MB.

| Version | Pages in a second (lowest to highest) | Middle wait | Memory at rest | Highest memory |
| --- | --- | --- | --- | --- |
| PHP, Laravel 12, default settings | 109 (100 to 110) | 219 ms | 37 MB | 214 MB |
| PHP, Laravel 12, same SQLite settings | 138 (129 to 138) | 346 ms | 36 MB | 208 MB |
| Rust, symfony-rs | 890 (869 to 923) | 55 ms | 18 MB | 217 MB |
| Rust, Laravel for Rust 0.7.0 | 2,218 (2,189 to 2,337) | 23 ms | 22 MB | 80 MB |
| Rust, axum | 4,265 (4,104 to 4,372) | 11 ms | 10 MB | 106 MB |
| **Rust, no framework (this repository)** | **5,625 (5,036 to 5,775)** | **7 ms** | **3 MB** | **107 MB** |
| Rust, axum, sessions in memory | 8,155 (7,623 to 8,621) | 6 ms | 10 MB | 141 MB |

What is equal: all Rust versions use `rusqlite` 0.43.0 with SQLite 3.54.1, 10 connections and the same
settings (WAL, `synchronous = normal`). All are built with Rust 1.101.0 and the default release settings
for glibc, without a dynamic library. All rows but the last keep a session row in the database for each
visit.

What is not equal: this program uses the memory allocator of glibc. The other Rust versions use mimalloc.
The last row writes nothing to the database for a new visitor, so do not compare it with the others. PHP is
Apache with mod_php and OPcache, and its own SQLite driver.

The C library is important. With musl (Alpine) in place of glibc, the axum version made 2,343 pages in a
second, and Laravel for Rust made 1,330. The Dockerfile here uses glibc. The Dockerfiles of the other three
Rust versions use musl.

Do not compare these numbers with numbers from another day. The README files of the other repositories have
older numbers. The full results are in `bench/load-results.json` and
`bench/load-results-one-connection.json`, and the test is `bench/load.py`. The PHP images are in
[laravel--chirper-laravel-rs](https://github.com/php2rust/laravel--chirper-laravel-rs/tree/main/bench).

## License

[MIT](LICENSE). The Laravel logos and the name are trademarks of Laravel Holdings Inc.
