//! The ssh_config directives neno doesn't honour although they change how
//! `ssh` would connect, and the warnings that name them.
//!
//! Directives neno honours (see [`SshConfig::resolve`](super::SshConfig::resolve)),
//! directives set to their "off" value, and directives that don't change
//! the connection (logging, `VisualHostKey`, `EscapeChar`, `Compression`,
//! `AddKeysToAgent`, …) give no warning. Neither do the deprecated keywords
//! OpenSSH itself ignores. Unknown keywords do, unless `IgnoreUnknown`
//! lists them.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ssh2_config::{
    AddressFamily, CanonicalizeHostname, ControlMaster, ControlPersist, ForwardAgent, HostParams,
    MatchContext, MatchCriterion, SessionType, StrictHostKeyChecking, Tunnel, YesNoAsk,
};

/// A directive in the user's ssh_config that applies to the Host but that
/// neno doesn't honour, although it changes how `ssh` would connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigWarning {
    /// The directive as ssh_config(5) spells it, such as `ProxyJump`, or a
    /// `Match` criterion such as `Match exec`.
    pub directive: String,
    message: String,
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl ConfigWarning {
    fn new(directive: impl Into<String>, message: String) -> ConfigWarning {
        ConfigWarning {
            directive: directive.into(),
            message,
        }
    }

    /// A `CertificateFile` that no `IdentityFile` holds the key of (or
    /// that can't be read).
    pub(in crate::ssh) fn unpaired_certificate(path: &Path) -> ConfigWarning {
        ConfigWarning::new(
            "CertificateFile",
            format!(
                "CertificateFile {} is not used: neno offers a certificate only together with \
                 the IdentityFile of its key, and none matches it",
                path.display()
            ),
        )
    }
}

const NO_PROXY: &str = "is not supported yet: neno connects to the Host directly";
const NO_SHARING: &str = "is not supported: neno doesn't share connections, it opens its own";
const NO_FORWARDING: &str = "is not supported: neno forwards no ports";
const NO_ENVIRONMENT: &str = "is not supported: neno sends no environment variables";
const OWN_SESSIONS: &str = "is ignored: neno starts its own Sessions on the Host";
const NO_COMMANDS: &str = "is not supported: neno runs no commands from ssh_config";
const OWN_ALGORITHMS: &str = "is not supported: neno negotiates its own algorithms";

/// Each unsupported directive: its name, whether the Host's settings use
/// it, and what neno does instead.
type Rule = (&'static str, fn(&HostParams) -> bool, &'static str);

const RULES: &[Rule] = &[
    // How the connection is routed.
    ("ProxyJump", |p| list_set(&p.proxy_jump), NO_PROXY),
    ("ProxyCommand", |p| set(&p.proxy_command), NO_PROXY),
    (
        "ControlMaster",
        |p| p.control_master.is_some_and(|m| m != ControlMaster::No),
        NO_SHARING,
    ),
    ("ControlPath", |p| set(&p.control_path), NO_SHARING),
    (
        "ControlPersist",
        |p| {
            p.control_persist
                .as_ref()
                .is_some_and(|c| *c != ControlPersist::No)
        },
        NO_SHARING,
    ),
    (
        "AddressFamily",
        |p| p.address_family.is_some_and(|a| a != AddressFamily::Any),
        "is not supported: neno connects over IPv4 or IPv6, whichever answers",
    ),
    (
        "BindAddress",
        |p| p.bind_address.is_some(),
        "is not supported: the system picks the local address",
    ),
    (
        "BindInterface",
        |p| p.bind_interface.is_some(),
        "is not supported: the system picks the local interface",
    ),
    (
        "CanonicalizeHostname",
        |p| {
            p.canonicalize_hostname
                .is_some_and(|c| c != CanonicalizeHostname::No)
        },
        "is not supported: neno uses host names as written",
    ),
    // How the user logs in.
    (
        "GSSAPIAuthentication",
        |p| p.gssapi_authentication == Some(true),
        "is not supported: neno has no Kerberos (GSSAPI) logins",
    ),
    (
        "HostbasedAuthentication",
        |p| p.hostbased_authentication == Some(true),
        "is not supported: neno has no host-based logins",
    ),
    (
        "PKCS11Provider",
        |p| set(&p.pkcs11_provider),
        "is not supported: use an ssh-agent that holds the token's keys",
    ),
    (
        "SecurityKeyProvider",
        |p| {
            p.security_key_provider
                .as_deref()
                .is_some_and(|provider| provider != "internal")
        },
        "is not supported: use an ssh-agent for security keys",
    ),
    // How the Host's key is checked.
    (
        "StrictHostKeyChecking",
        |p| {
            p.strict_host_key_checking
                .is_some_and(|s| s != StrictHostKeyChecking::Ask)
        },
        "is ignored: neno asks before trusting a new host key and refuses a changed one",
    ),
    (
        "NoHostAuthenticationForLocalhost",
        |p| p.no_host_authentication_for_localhost == Some(true),
        "is ignored: neno checks host keys for localhost too",
    ),
    (
        "CheckHostIP",
        |p| p.check_host_ip == Some(true),
        "is not supported: neno checks the host key under the Host's name only",
    ),
    (
        "VerifyHostKeyDNS",
        |p| p.verify_host_key_dns.is_some_and(|v| v != YesNoAsk::No),
        "is not supported: neno checks host keys against known_hosts only",
    ),
    (
        "KnownHostsCommand",
        |p| set(&p.known_hosts_command),
        NO_COMMANDS,
    ),
    (
        "RevokedHostKeys",
        |p| list_set(&p.revoked_host_keys),
        "is not supported: neno honours @revoked lines in known_hosts, not revocation lists",
    ),
    (
        "HostKeyAlgorithms",
        |p| !p.host_key_algorithms.is_default(),
        OWN_ALGORITHMS,
    ),
    (
        "KexAlgorithms",
        |p| !p.kex_algorithms.is_default(),
        OWN_ALGORITHMS,
    ),
    ("Ciphers", |p| !p.ciphers.is_default(), OWN_ALGORITHMS),
    ("MACs", |p| !p.mac.is_default(), OWN_ALGORITHMS),
    (
        "PubkeyAcceptedAlgorithms",
        |p| !p.pubkey_accepted_algorithms.is_default(),
        OWN_ALGORITHMS,
    ),
    (
        "RequiredRSASize",
        |p| p.required_rsa_size.is_some(),
        "is not supported: neno doesn't enforce a minimum RSA key size",
    ),
    // What the connection carries.
    (
        "ForwardAgent",
        |p| {
            p.forward_agent
                .as_ref()
                .is_some_and(|f| *f != ForwardAgent::No)
        },
        "is ignored: neno never forwards the ssh-agent",
    ),
    (
        "ForwardX11",
        |p| p.forward_x11 == Some(true),
        "is not supported: neno forwards no X11 connections",
    ),
    (
        "LocalForward",
        |p| !p.local_forward.is_empty(),
        NO_FORWARDING,
    ),
    (
        "RemoteForward",
        |p| !p.remote_forward.is_empty(),
        NO_FORWARDING,
    ),
    (
        "DynamicForward",
        |p| !p.dynamic_forward.is_empty(),
        NO_FORWARDING,
    ),
    (
        "Tunnel",
        |p| p.tunnel.is_some_and(|t| t != Tunnel::No),
        "is not supported: neno opens no tunnel devices",
    ),
    ("RemoteCommand", |p| set(&p.remote_command), OWN_SESSIONS),
    (
        "SessionType",
        |p| p.session_type.is_some_and(|s| s != SessionType::Default),
        OWN_SESSIONS,
    ),
    (
        "SetEnv",
        |p| p.set_env.as_ref().is_some_and(|e| !e.0.is_empty()),
        NO_ENVIRONMENT,
    ),
    ("SendEnv", |p| !p.send_env.is_empty(), NO_ENVIRONMENT),
    (
        "LocalCommand",
        |p| p.permit_local_command == Some(true) && set(&p.local_command),
        NO_COMMANDS,
    ),
];

/// A string option set to something other than `none`.
fn set(value: &Option<String>) -> bool {
    value
        .as_deref()
        .is_some_and(|value| !value.eq_ignore_ascii_case("none"))
}

/// A list option set to something other than `none`.
fn list_set(value: &Option<Vec<String>>) -> bool {
    value.as_deref().is_some_and(|values| match values {
        [] => false,
        [only] => !only.eq_ignore_ascii_case("none"),
        _ => true,
    })
}

/// The warnings for a Host's resolved settings, given the `Match` blocks
/// that were skipped because neno can't evaluate them.
pub(super) fn warnings(params: &HostParams, skipped: &SkippedMatches) -> Vec<ConfigWarning> {
    let mut warnings: Vec<ConfigWarning> = RULES
        .iter()
        .filter(|(_, applies, _)| applies(params))
        .map(|(directive, _, why)| ConfigWarning::new(*directive, format!("{directive} {why}")))
        .collect();

    let ignore: Vec<&str> = params
        .ignore_unknown
        .iter()
        .flatten()
        .flat_map(|patterns| patterns.split(','))
        .map(str::trim)
        .collect();
    let mut unknown: Vec<&String> = params
        .ignored_fields
        .keys()
        .filter(|keyword| !pattern_list_matches(&ignore, keyword))
        .collect();
    unknown.sort();
    warnings.extend(unknown.into_iter().map(|keyword| {
        ConfigWarning::new(
            keyword.as_str(),
            format!("{keyword} is not an ssh_config directive neno knows, so it was ignored"),
        )
    }));

    for (criterion, argument) in skipped.0.lock().expect("not poisoned").iter() {
        let why = if *criterion == "exec" {
            "neno runs no commands from ssh_config"
        } else {
            "neno can't evaluate it"
        };
        warnings.push(ConfigWarning::new(
            format!("Match {criterion}"),
            format!(
                "Match {criterion} {argument:?} is not supported ({why}), so the settings of \
                 that Match block were not applied"
            ),
        ));
    }
    warnings
}

/// The `Match` criteria seen while resolving that neno can't evaluate. Each
/// makes its block not apply.
#[derive(Clone, Debug, Default)]
pub(super) struct SkippedMatches(Arc<Mutex<Vec<(&'static str, String)>>>);

impl SkippedMatches {
    /// The decision for `ssh2_config`'s match hook: "can't tell", which
    /// skips the block, noted for a warning.
    pub(super) fn decide(&self, context: &MatchContext<'_>) -> Option<bool> {
        let (criterion, argument) = match context.criterion {
            MatchCriterion::Exec(argument) => ("exec", argument),
            MatchCriterion::LocalNetwork(argument) => ("localnetwork", argument),
            MatchCriterion::Tagged(argument) => ("tagged", argument),
            MatchCriterion::Command(argument) => ("command", argument),
            MatchCriterion::Version(argument) => ("version", argument),
            MatchCriterion::SessionType(argument) => ("sessiontype", argument),
            _ => return None,
        };
        let mut skipped = self.0.lock().expect("not poisoned");
        let entry = (criterion, argument.clone());
        if !skipped.contains(&entry) {
            skipped.push(entry);
        }
        None
    }
}

/// Whether `keyword` matches the pattern list (`*`, `?`, `!negation`),
/// ignoring case, like OpenSSH's `IgnoreUnknown`.
fn pattern_list_matches(patterns: &[&str], keyword: &str) -> bool {
    let keyword = keyword.to_ascii_lowercase();
    let mut matched = false;
    for pattern in patterns {
        let (negated, pattern) = match pattern.strip_prefix('!') {
            Some(pattern) => (true, pattern),
            None => (false, *pattern),
        };
        if wildcard_matches(pattern.to_ascii_lowercase().as_bytes(), keyword.as_bytes()) {
            if negated {
                return false;
            }
            matched = true;
        }
    }
    matched
}

fn wildcard_matches(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|skip| wildcard_matches(rest, &text[skip..])),
        Some((b'?', rest)) => !text.is_empty() && wildcard_matches(rest, &text[1..]),
        Some((c, rest)) => text.first() == Some(c) && wildcard_matches(rest, &text[1..]),
    }
}
