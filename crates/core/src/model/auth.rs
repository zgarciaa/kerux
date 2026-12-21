//! `[auth]` tables ([spec](../../../../docs/collection-format.md#auth)) and
//! [`Sensitive`], the string type of the fields that can hold a credential.

use std::fmt;

use serde::{Deserialize, Deserializer};

use super::check_fields;

/// A string that can hold a credential: a token, a password, an API key.
/// Kerux writes a secret variable in these fields (`"{{api_token}}"`), but a
/// literal written by hand still works, so `Debug` and `Display` print
/// `***` whatever the content. [`Sensitive::expose`] gives the text.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Sensitive(String);

impl Sensitive {
    pub fn new(text: impl Into<String>) -> Self {
        Sensitive(text.into())
    }

    /// The text, for resolving variables and building the request; never for
    /// logs or history.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Sensitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl fmt::Display for Sensitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl<'de> Deserialize<'de> for Sensitive {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Sensitive)
    }
}

/// How a request authenticates. The default, [`Auth::Inherit`], is the one of
/// folder and request files; the collection file defaults to [`Auth::None`]
/// and does not take `inherit`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawAuth")]
pub enum Auth {
    /// The auth of the nearest folder above that does not inherit, or of the
    /// collection.
    #[default]
    Inherit,
    /// Nothing, even if a folder or the collection has auth.
    None,
    /// `Authorization: Bearer <token>`.
    Bearer { token: Sensitive },
    /// `Authorization: Basic <base64(username:password)>`.
    Basic {
        username: String,
        password: Sensitive,
    },
    /// A header or a query parameter named `name`.
    ApiKey {
        name: String,
        value: Sensitive,
        location: ApiKeyLocation,
    },
}

impl Auth {
    /// The field that holds the credential, by its name in the file, and its
    /// text: the token, the password or the key.
    pub fn credential(&self) -> Option<(&'static str, &Sensitive)> {
        match self {
            Auth::Inherit | Auth::None => None,
            Auth::Bearer { token } => Some(("token", token)),
            Auth::Basic { password, .. } => Some(("password", password)),
            Auth::ApiKey { value, .. } => Some(("value", value)),
        }
    }

    /// The text of [`Auth::credential`], to change it.
    pub fn credential_mut(&mut self) -> Option<&mut Sensitive> {
        match self {
            Auth::Inherit | Auth::None => None,
            Auth::Bearer { token } => Some(token),
            Auth::Basic { password, .. } => Some(password),
            Auth::ApiKey { value, .. } => Some(value),
        }
    }
}

/// Where an API key goes: the `in` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiKeyLocation {
    Header,
    Query,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AuthType {
    Inherit,
    None,
    Bearer,
    Basic,
    ApiKey,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAuth {
    #[serde(rename = "type")]
    kind: AuthType,
    token: Option<Sensitive>,
    username: Option<String>,
    password: Option<Sensitive>,
    name: Option<String>,
    value: Option<Sensitive>,
    #[serde(rename = "in")]
    location: Option<ApiKeyLocation>,
}

impl TryFrom<RawAuth> for Auth {
    type Error = String;

    fn try_from(raw: RawAuth) -> Result<Self, String> {
        let present = [
            ("token", raw.token.is_some()),
            ("username", raw.username.is_some()),
            ("password", raw.password.is_some()),
            ("name", raw.name.is_some()),
            ("value", raw.value.is_some()),
            ("in", raw.location.is_some()),
        ];
        let (what, fields): (&str, &[&str]) = match raw.kind {
            AuthType::Inherit => ("auth type `inherit`", &[]),
            AuthType::None => ("auth type `none`", &[]),
            AuthType::Bearer => ("auth type `bearer`", &["token"]),
            AuthType::Basic => ("auth type `basic`", &["username", "password"]),
            AuthType::ApiKey => ("auth type `api_key`", &["name", "value", "in"]),
        };
        // Every field of every type is required.
        check_fields(what, &present, fields, fields)?;
        Ok(match raw.kind {
            AuthType::Inherit => Auth::Inherit,
            AuthType::None => Auth::None,
            AuthType::Bearer => Auth::Bearer {
                token: raw.token.unwrap_or_default(),
            },
            AuthType::Basic => Auth::Basic {
                username: raw.username.unwrap_or_default(),
                password: raw.password.unwrap_or_default(),
            },
            AuthType::ApiKey => Auth::ApiKey {
                name: raw.name.unwrap_or_default(),
                value: raw.value.unwrap_or_default(),
                location: raw.location.unwrap_or(ApiKeyLocation::Header),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_text_never_prints() {
        let token = Sensitive::new("s3cr3t-token");
        assert_eq!(format!("{token}"), "***");
        assert_eq!(format!("{token:?}"), "***");
        assert_eq!(format!("{token:#?}"), "***");
        assert_eq!(token.expose(), "s3cr3t-token");
    }

    #[test]
    fn auth_debug_hides_every_credential() {
        let auths = [
            Auth::Bearer {
                token: Sensitive::new("s3cr3t-token"),
            },
            Auth::Basic {
                username: "ada".into(),
                password: Sensitive::new("s3cr3t-password"),
            },
            Auth::ApiKey {
                name: "X-Api-Key".into(),
                value: Sensitive::new("s3cr3t-key"),
                location: ApiKeyLocation::Query,
            },
        ];
        for auth in auths {
            for shown in [format!("{auth:?}"), format!("{auth:#?}")] {
                assert!(!shown.contains("s3cr3t"), "{shown}");
                assert!(shown.contains("***"), "{shown}");
            }
        }
    }
}
