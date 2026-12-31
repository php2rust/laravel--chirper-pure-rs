//! The validation rules, with Laravel's texts.

use crate::email::is_email;
use crate::input::Value;
use crate::text::json_string;

/// A rule for a field.
pub enum Rule<'a> {
    /// `required`
    Required,
    /// `string`
    String,
    /// `email`
    Email,
    /// `min:8`
    Min(usize),
    /// `max:255`
    Max(usize),
    /// `confirmed`, with the value of the second field.
    Confirmed(&'a Value),
}

/// Fields with their messages, in the order of the checks.
#[derive(Debug, Default)]
pub struct Errors(pub Vec<(&'static str, Vec<String>)>);

impl Errors {
    /// Adds a message.
    pub fn add(&mut self, field: &'static str, message: impl Into<String>) {
        match self.0.iter_mut().find(|error| error.0 == field) {
            Some(error) => error.1.push(message.into()),
            None => self.0.push((field, vec![message.into()])),
        }
    }

    /// Whether this field has a message.
    pub fn has(&self, field: &str) -> bool {
        self.0.iter().any(|error| error.0 == field)
    }

    /// Checks a field.
    pub fn check(&mut self, field: &'static str, value: &Value, rules: &[Rule<'_>]) {
        // Laravel has one text for letters and for the parts of an array.
        let size = match value {
            Value::Array(count) => *count,
            _ => value.text().unwrap_or_default().chars().count(),
        };
        for rule in rules {
            // Without a value only `required` counts.
            if *value == Value::Null && !matches!(rule, Rule::Required) {
                continue;
            }
            let problem = match rule {
                Rule::Required => (*value == Value::Null).then(|| "is required.".into()),
                Rule::String => {
                    (!matches!(value, Value::Text(_))).then(|| "must be a string.".into())
                }
                Rule::Email => (!matches!(value, Value::Text(text) if is_email(text)))
                    .then(|| "must be a valid email address.".into()),
                Rule::Min(min) => {
                    (size < *min).then(|| format!("must be at least {min} characters."))
                }
                Rule::Max(max) => {
                    (size > *max).then(|| format!("must not be greater than {max} characters."))
                }
                // Two arrays: only their lengths are known here, and no page sends them.
                Rule::Confirmed(second) => (value != *second || matches!(value, Value::Array(_)))
                    .then(|| "confirmation does not match.".into()),
            };
            if let Some(problem) = problem {
                self.add(field, format!("The {field} field {problem}"));
            }
        }
    }

    /// The answer for a program.
    pub fn json(&self) -> String {
        let mut all = self.0.iter().flat_map(|error| &error.1);
        let mut summary = all.next().cloned().unwrap_or_default();
        match all.count() {
            0 => {}
            1 => summary.push_str(" (and 1 more error)"),
            more => summary.push_str(&format!(" (and {more} more errors)")),
        }
        let mut out = String::from("{\"message\":");
        json_string(&summary, true, &mut out);
        out.push_str(",\"errors\":{");
        for (at, (field, messages)) in self.0.iter().enumerate() {
            out.push_str(if at == 0 { "" } else { "," });
            json_string(field, true, &mut out);
            for (at, message) in messages.iter().enumerate() {
                out.push_str(if at == 0 { ":[" } else { "," });
                json_string(message, true, &mut out);
            }
            out.push(']');
        }
        out.push_str("}}");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_the_ones_of_laravel() {
        let text = |text: &str| Value::Text(text.into());
        let mut errors = Errors::default();
        errors.check(
            "name",
            &Value::Null,
            &[Rule::Required, Rule::String, Rule::Max(3)],
        );
        errors.check(
            "email",
            &Value::Array(1),
            &[Rule::Required, Rule::String, Rule::Email],
        );
        errors.check(
            "password",
            &text("éé"),
            &[Rule::Min(3), Rule::Confirmed(&text("x"))],
        );
        errors.check(
            "message",
            &text("ééé"),
            &[Rule::Required, Rule::String, Rule::Max(3)],
        );
        assert_eq!(
            errors.json(),
            "{\"message\":\"The name field is required. (and 4 more errors)\",\"errors\":{\
             \"name\":[\"The name field is required.\"],\
             \"email\":[\"The email field must be a string.\",\
             \"The email field must be a valid email address.\"],\
             \"password\":[\"The password field must be at least 3 characters.\",\
             \"The password field confirmation does not match.\"]}}"
        );
    }
}
