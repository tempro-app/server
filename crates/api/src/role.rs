//! Process roles. The same binary runs every role; Kubernetes runs one role
//! per Deployment, self-hosted installs run them all in one process.

use std::fmt;
use std::str::FromStr;

use serde::Serialize;

/// A responsibility a `tempro` process can take on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// REST API, public pages, business websites and the embedded panel.
    Api,
    /// WebSocket / SSE fan-out of real-time events.
    Realtime,
    /// Background job queue: reminders, emails, recurring bookings, stats.
    Worker,
    /// Hub: identity, directory, instance registry, push relay.
    Hub,
}

impl Role {
    /// Every role, in canonical order.
    pub const ALL: [Self; 4] = [Self::Api, Self::Realtime, Self::Worker, Self::Hub];

    /// Lower-case name used on the command line and in the API.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Realtime => "realtime",
            Self::Worker => "worker",
            Self::Hub => "hub",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Errors raised when parsing a role list such as `api,realtime`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RoleParseError {
    /// The list is empty.
    #[error("at least one role is required")]
    Empty,
    /// One entry is not a known role.
    #[error("unknown role `{0}` (expected all, api, realtime, worker or hub)")]
    Unknown(String),
}

/// A non-empty set of roles, iterated in canonical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleSet {
    bits: u8,
}

impl RoleSet {
    /// Every role (`--role all`), the self-hosted default.
    #[must_use]
    pub const fn all() -> Self {
        Self { bits: 0b1111 }
    }

    /// Whether `role` is part of the set.
    #[must_use]
    pub const fn contains(&self, role: Role) -> bool {
        self.bits & Self::bit(role) != 0
    }

    /// Roles in canonical order.
    pub fn iter(&self) -> impl Iterator<Item = Role> + '_ {
        Role::ALL.into_iter().filter(|role| self.contains(*role))
    }

    const fn bit(role: Role) -> u8 {
        1 << (role as u8)
    }
}

impl FromStr for RoleSet {
    type Err = RoleParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut bits = 0;
        for name in s.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if name.eq_ignore_ascii_case("all") {
                bits |= Self::all().bits;
                continue;
            }
            let role = Role::ALL
                .into_iter()
                .find(|r| r.as_str().eq_ignore_ascii_case(name))
                .ok_or_else(|| RoleParseError::Unknown(name.to_owned()))?;
            bits |= Self::bit(role);
        }
        if bits == 0 {
            return Err(RoleParseError::Empty);
        }
        Ok(Self { bits })
    }
}

impl fmt::Display for RoleSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.iter().map(Role::as_str).collect();
        f.write_str(&names.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_expands_to_every_role() {
        let set: RoleSet = "all".parse().expect("valid");
        assert_eq!(set, RoleSet::all());
        assert_eq!(set.iter().collect::<Vec<_>>(), Role::ALL.to_vec());
    }

    #[test]
    fn roles_can_be_combined_and_are_deduplicated() {
        let set: RoleSet = " realtime , API,realtime".parse().expect("valid");
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            vec![Role::Api, Role::Realtime]
        );
        assert!(!set.contains(Role::Hub));
        assert_eq!(set.to_string(), "api,realtime");
    }

    #[test]
    fn empty_list_is_rejected() {
        assert_eq!("".parse::<RoleSet>(), Err(RoleParseError::Empty));
        assert_eq!(" , ".parse::<RoleSet>(), Err(RoleParseError::Empty));
    }

    #[test]
    fn unknown_role_is_rejected() {
        let err = "api,db".parse::<RoleSet>().expect_err("unknown");
        assert_eq!(err, RoleParseError::Unknown("db".into()));
        assert_eq!(
            err.to_string(),
            "unknown role `db` (expected all, api, realtime, worker or hub)"
        );
    }

    #[test]
    fn role_display_matches_cli_name() {
        assert_eq!(Role::Hub.to_string(), "hub");
        assert_eq!(Role::Worker.as_str(), "worker");
    }
}
