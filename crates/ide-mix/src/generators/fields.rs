//! Schema fields for `phx.gen.*` (ADR 0511): `name:type[:arg][:unique][:redact]`, with the
//! types Phoenix's `Mix.Phoenix.Schema` accepts (1.7 and 1.8: the same list), checked here
//! so the form says what is wrong before anything runs.

use std::fmt;

/// Types that take no argument, in the order the form lists them (most used first).
pub const SIMPLE_TYPES: &[&str] = &[
    "string",
    "text",
    "integer",
    "boolean",
    "decimal",
    "float",
    "date",
    "time",
    "time_usec",
    "naive_datetime",
    "naive_datetime_usec",
    "utc_datetime",
    "utc_datetime_usec",
    "uuid",
    "binary",
    "map",
];

/// Types an `array:<inner>` may hold (Phoenix passes any simple type through; these are
/// the ones Ecto can store in an array column).
pub const ARRAY_INNER: &[&str] = &[
    "string",
    "integer",
    "boolean",
    "decimal",
    "float",
    "date",
    "time",
    "naive_datetime",
    "utc_datetime",
    "uuid",
    "binary",
    "map",
];

/// A field's type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldType {
    /// One of [`SIMPLE_TYPES`].
    Simple(String),
    /// `array:<inner>`.
    Array(String),
    /// `references:<table>`: a `belongs_to` and a foreign key.
    References(String),
    /// `enum:<a>:<b>…`: `Ecto.Enum` with these values.
    Enum(Vec<String>),
}

impl Default for FieldType {
    fn default() -> Self {
        FieldType::Simple("string".to_owned())
    }
}

impl FieldType {
    /// The type's name as the form shows it: `string`, `array`, `references`, `enum`.
    pub fn name(&self) -> &str {
        match self {
            FieldType::Simple(s) => s,
            FieldType::Array(_) => "array",
            FieldType::References(_) => "references",
            FieldType::Enum(_) => "enum",
        }
    }
}

/// One field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    /// The field name (snake_case).
    pub name: String,
    /// Its type.
    pub ty: FieldType,
    /// `:unique` (a unique index and constraint).
    pub unique: bool,
    /// `:redact` (hidden from `inspect`).
    pub redact: bool,
}

/// Why a field is not valid. `index` is its position in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldError {
    /// Which field (0-based).
    pub index: usize,
    /// What is wrong, as a short sentence for the form.
    pub message: String,
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "field {}: {}", self.index + 1, self.message)
    }
}

/// Names Phoenix's generators add themselves, or that break the generated schema.
const RESERVED: &[&str] = &["id", "inserted_at", "updated_at"];

/// `[a-z_][a-z0-9_]*`: an atom the generator can use without quoting, and a column name.
pub fn is_snake(s: &str) -> bool {
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase() || c == b'_')
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

impl Field {
    /// A field of a simple type.
    pub fn new(name: &str, ty: &str) -> Self {
        Field {
            name: name.to_owned(),
            ty: FieldType::Simple(ty.to_owned()),
            ..Field::default()
        }
    }

    /// The generator argument: `price:decimal`, `tags:array:string`,
    /// `user_id:references:users`, `status:enum:draft:published`, then `:unique`, `:redact`.
    pub fn arg(&self) -> String {
        let mut s = self.name.clone();
        s.push(':');
        match &self.ty {
            FieldType::Simple(t) => s.push_str(t),
            FieldType::Array(t) => {
                s.push_str("array:");
                s.push_str(t);
            }
            FieldType::References(t) => {
                s.push_str("references:");
                s.push_str(t);
            }
            FieldType::Enum(vs) => {
                s.push_str("enum");
                for v in vs {
                    s.push(':');
                    s.push_str(v);
                }
            }
        }
        if self.unique {
            s.push_str(":unique");
        }
        if self.redact {
            s.push_str(":redact");
        }
        s
    }

    /// Checks the name and the type (not duplicates; see [`validate`]).
    pub fn check(&self) -> Result<(), String> {
        let n = self.name.trim();
        if n.is_empty() {
            return Err("give the field a name".to_owned());
        }
        if !is_snake(n) {
            return Err(format!(
                "`{n}` is not a valid name: use lower case letters, digits and _"
            ));
        }
        if RESERVED.contains(&n) {
            return Err(format!("`{n}` is added by the generator"));
        }
        match &self.ty {
            FieldType::Simple(t) if SIMPLE_TYPES.contains(&t.as_str()) => Ok(()),
            FieldType::Simple(t) => Err(format!(
                "unknown type `{t}`; the types are {}, array, references and enum",
                SIMPLE_TYPES.join(", ")
            )),
            FieldType::Array(t) if ARRAY_INNER.contains(&t.as_str()) => Ok(()),
            FieldType::Array(t) if t.is_empty() => {
                Err("an array needs the type of its elements".to_owned())
            }
            FieldType::Array(t) => Err(format!("`{t}` cannot be an array element type")),
            FieldType::References(t) if t.is_empty() => {
                Err("references needs the table it points to".to_owned())
            }
            FieldType::References(t) if !is_snake(t) => {
                Err(format!("`{t}` is not a valid table name"))
            }
            FieldType::References(_) => {
                if n.ends_with("_id") {
                    Ok(())
                } else {
                    Err(format!(
                        "a reference is named after its key: `{n}_id`, not `{n}`"
                    ))
                }
            }
            FieldType::Enum(vs) if vs.is_empty() => {
                Err("an enum needs at least one value".to_owned())
            }
            FieldType::Enum(vs) => {
                for v in vs {
                    if !is_snake(v) {
                        return Err(format!(
                            "enum value `{v}` must be lower case letters, digits and _"
                        ));
                    }
                }
                let mut seen = std::collections::BTreeSet::new();
                for v in vs {
                    if !seen.insert(v) {
                        return Err(format!("enum value `{v}` is listed twice"));
                    }
                }
                Ok(())
            }
        }
    }
}

/// Checks every field and that no name repeats. Empty rows (no name, default type) are
/// skipped: the form keeps one blank row at the end.
pub fn validate(fields: &[Field]) -> Vec<FieldError> {
    let mut errs = Vec::new();
    let mut seen = std::collections::BTreeMap::new();
    for (i, f) in fields.iter().enumerate() {
        if is_blank(f) {
            continue;
        }
        if let Err(message) = f.check() {
            errs.push(FieldError { index: i, message });
            continue;
        }
        if let Some(first) = seen.insert(f.name.trim().to_owned(), i) {
            errs.push(FieldError {
                index: i,
                message: format!("`{}` is already field {}", f.name.trim(), first + 1),
            });
        }
    }
    errs
}

/// A row the user has not filled in.
pub fn is_blank(f: &Field) -> bool {
    f.name.trim().is_empty() && f.ty == FieldType::default() && !f.unique && !f.redact
}

/// Parses `name:type…` as typed on a command line (for pasting a field list): the same
/// grammar Phoenix reads. A bare `name` is a string.
pub fn parse_field(s: &str) -> Result<Field, String> {
    let mut parts: Vec<&str> = s.split(':').collect();
    let mut unique = false;
    let mut redact = false;
    while parts.len() > 1 {
        match parts.last() {
            Some(&"unique") => unique = true,
            Some(&"redact") => redact = true,
            _ => break,
        }
        parts.pop();
    }
    let name = parts[0].to_owned();
    let ty = match parts.get(1).copied() {
        None => FieldType::default(),
        Some("array") => FieldType::Array(parts.get(2).copied().unwrap_or("").to_owned()),
        Some("references") => FieldType::References(parts.get(2).copied().unwrap_or("").to_owned()),
        Some("enum") => FieldType::Enum(parts[2..].iter().map(|v| (*v).to_owned()).collect()),
        // Phoenix maps `datetime` to `naive_datetime`.
        Some("datetime") => FieldType::Simple("naive_datetime".to_owned()),
        Some(t) => {
            if parts.len() > 2 {
                return Err(format!("`{s}`: `{t}` takes no argument"));
            }
            FieldType::Simple(t.to_owned())
        }
    };
    let f = Field {
        name,
        ty,
        unique,
        redact,
    };
    f.check().map(|()| f)
}

/// Parses a whitespace-separated field list; the first bad entry is the error.
pub fn parse_fields(s: &str) -> Result<Vec<Field>, String> {
    s.split_whitespace().map(parse_field).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_round_trip() {
        for s in [
            "name:string",
            "price:decimal",
            "tags:array:string",
            "user_id:references:users",
            "status:enum:draft:published",
            "email:string:unique",
            "token:binary:redact",
            "slug:string:unique:redact",
        ] {
            let f = parse_field(s).unwrap();
            assert_eq!(f.arg(), s, "{s}");
        }
        assert_eq!(parse_field("title").unwrap().arg(), "title:string");
        assert_eq!(
            parse_field("at:datetime").unwrap().arg(),
            "at:naive_datetime"
        );
    }

    #[test]
    fn types_are_validated() {
        let bad = [
            ("price:money", "unknown type `money`"),
            ("tags:array", "needs the type of its elements"),
            ("tags:array:widget", "cannot be an array element type"),
            ("user:references:users", "`user_id`"),
            ("user_id:references", "needs the table"),
            ("status:enum", "at least one value"),
            ("status:enum:Draft", "lower case"),
            ("status:enum:a:a", "listed twice"),
            ("Name:string", "not a valid name"),
            ("id:integer", "added by the generator"),
            ("name:string:x", "takes no argument"),
        ];
        for (s, want) in bad {
            let e = parse_field(s).unwrap_err();
            assert!(e.contains(want), "{s}: {e}");
        }
    }

    #[test]
    fn duplicates_and_blank_rows() {
        let fields = vec![
            Field::new("name", "string"),
            Field::default(),
            Field::new("name", "text"),
            Field::new("bad name", "string"),
        ];
        let errs = validate(&fields);
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].index, 2);
        assert!(errs[0].message.contains("already field 1"));
        assert_eq!(errs[1].index, 3);
        assert!(parse_fields("a:string b:integer:unique").unwrap().len() == 2);
    }
}
