//! The harness identities this program can sign in, and where each keeps it.
//!
//! A harness keeps its configuration and its authentication in one directory,
//! and one environment variable selects which. The service runs as a system
//! user with no home and cannot see anybody else's, so every identity here
//! keeps that directory under the state directory instead — the one place the
//! service's unit lets it write — and the sign-in command and every supervision
//! turn are pointed at the same one.
//!
//! [`SIGN_INS`] is the whole of what that takes, as data. Each variable is
//! `OneHarness`'s own constant rather than a spelling of it, and each program
//! is held by this crate's own tests to the one `OneHarness`'s registry runs
//! for that identity. Nothing here runs either: the command-line program runs
//! the sign-in, and `OneHarness` runs the turns.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use oneharness_core::io::usage::{CLAUDE_IDENTITY_ENV, CODEX_IDENTITY_ENV};

use crate::config::{ConfigError, EnvAssignment, HarnessIdentity};

/// The directory under the state directory every identity's own directory is
/// kept in.
pub const HARNESS_DIRECTORY: &str = "harness";

/// One harness identity this program can sign in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HarnessSignIn {
    /// The identity, as `OneHarness` names it and a configuration selects it.
    // llmlint: ignore[invalid_states_unrepresentable] `HarnessIdentity` owns a `String` and cannot be built in a const table. The fields are private, so `SIGN_INS` is the only place an entry is constructed, and this crate's tests hold every identity to one OneHarness's registry runs.
    identity: &'static str,
    /// The variable selecting the directory that harness keeps its sign-in in.
    config_env: &'static str,
    /// The program `OneHarness` runs for that identity.
    program: &'static str,
    /// The arguments of that harness's own interactive sign-in.
    arguments: &'static [&'static str],
    /// Where npm's package keeps the native program, relative to the directory
    /// npm writes the program's `.cmd` launcher into, for a harness npm installs
    /// as a native program behind that launcher. `None` for one it does not.
    npm_program: Option<&'static str>,
    /// What every turn on this harness runs with beyond its sign-in, as
    /// `NAME=value`: a program that replaces itself while a print is supervised
    /// leaves the next turn with no program to start.
    // llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml.
    session_env: &'static [&'static str],
    /// That harness's own command answering whether it is signed in, when
    /// this program knows one; `None` for a harness it knows none of.
    status: Option<SignInStatus>,
}

/// One harness's own command answering whether it is signed in, and the one
/// field of its answer that says so.
///
/// Only that field is ever read. The rest of what the command prints — an
/// account, an organization, whatever a later release adds — is never kept,
/// logged or echoed, because a check that repeated it would be a way for the
/// sign-in's own details to leave the directory it is kept in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignInStatus {
    /// The command's arguments, after the harness's own program.
    arguments: &'static [&'static str],
    /// The top-level field of its JSON answer that is `true` when signed in.
    signed_in_field: &'static str,
}

impl SignInStatus {
    /// The command's arguments, after the harness's own program.
    #[must_use]
    pub const fn arguments(&self) -> &'static [&'static str] {
        self.arguments
    }

    /// Whether what the command printed says the harness is signed in: the
    /// declared field when it is a boolean, and `None` when the answer is not
    /// a JSON object carrying one — which says nothing either way.
    #[must_use]
    pub fn signed_in(&self, printed: &str) -> Option<bool> {
        serde_json::from_str::<serde_json::Value>(printed.trim())
            .ok()?
            .get(self.signed_in_field)?
            .as_bool()
    }
}

/// Every harness identity this program can sign in, and there is no other.
///
/// Each sign-in is the one that harness's own help names: `claude auth login`
/// ("Sign in to your Anthropic account"), and `codex login` in its device-code
/// form, which is the one that completes on a machine with no browser — the
/// board beside a printer is reached over a terminal.
pub const SIGN_INS: [HarnessSignIn; 2] = [
    HarnessSignIn {
        identity: "claude-code",
        config_env: CLAUDE_IDENTITY_ENV,
        program: "claude",
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] A third-party CLI's login command has no machine-readable source: OneHarness declares each harness's program, which the tests hold `program` to, but not its sign-in. This is read from `claude auth login --help`, and a gate drift check would have to install and run the paid provider's CLI.
        arguments: &["auth", "login"],
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] npm's layout for this package has no machine-readable source: the package's own `bin` entry names `bin/claude.exe`, which its install step replaces with the platform's native program, and the `claude.cmd` launcher npm writes beside `node_modules` runs that file.
        npm_program: Some("node_modules/@anthropic-ai/claude-code/bin/claude.exe"),
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
        session_env: &["DISABLE_AUTOUPDATER=1"],
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] A third-party CLI's status command has no machine-readable source: this is read from `claude auth status --help`, which answers a JSON object whose `loggedIn` says whether it is signed in, and a gate drift check would have to install and run the paid provider's CLI.
        status: Some(SignInStatus {
            arguments: &["auth", "status", "--json"],
            signed_in_field: "loggedIn",
        }),
    },
    HarnessSignIn {
        identity: "codex",
        config_env: CODEX_IDENTITY_ENV,
        program: "codex",
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] A third-party CLI's login command has no machine-readable source: OneHarness declares each harness's program, which the tests hold `program` to, but not its sign-in. This is read from `codex login --help`, and a gate drift check would have to install and run the paid provider's CLI.
        arguments: &["login", "--device-auth"],
        npm_program: None,
        session_env: &[],
        // No status command this program knows the answer of: whether it is
        // signed in is then decided by its turn alone.
        status: None,
    },
];

impl HarnessSignIn {
    /// The entry for one configured harness, when this program can sign it in.
    #[must_use]
    pub fn of(harness: &HarnessIdentity) -> Option<&'static Self> {
        SIGN_INS
            .iter()
            .find(|entry| entry.identity == harness.as_str())
    }

    /// Every identity this program can sign in, in the order declared.
    #[must_use]
    pub fn supported() -> Vec<&'static str> {
        SIGN_INS.iter().map(|entry| entry.identity).collect()
    }

    /// The identity, as a configuration selects it.
    #[must_use]
    pub const fn identity(&self) -> &'static str {
        self.identity
    }

    /// The variable selecting the directory this harness keeps its sign-in in.
    #[must_use]
    pub const fn config_env(&self) -> &'static str {
        self.config_env
    }

    /// The program `OneHarness` runs for this identity, which is the program
    /// the sign-in is made with.
    #[must_use]
    pub const fn program(&self) -> &'static str {
        self.program
    }

    /// What every turn on this harness runs with beyond its sign-in.
    ///
    /// # Errors
    ///
    /// Returns the [`ConfigError`] of an assignment that is none, which no entry
    /// of [`SIGN_INS`] is held to writing.
    pub fn session_assignments(&self) -> Result<Vec<EnvAssignment>, ConfigError> {
        self.session_env
            .iter()
            .map(|assigned| EnvAssignment::new(assigned))
            .collect()
    }

    /// The arguments of this harness's own interactive sign-in.
    #[must_use]
    pub const fn arguments(&self) -> &'static [&'static str] {
        self.arguments
    }

    /// This harness's own command answering whether it is signed in, when
    /// this program knows one.
    #[must_use]
    pub const fn status_command(&self) -> Option<&SignInStatus> {
        self.status.as_ref()
    }

    /// The native program behind npm's launcher, when a search of `path` finds
    /// that launcher and no program of the harness's own name.
    ///
    /// On Windows npm installs a harness as a `.cmd` launcher, and a program
    /// started by name is looked for as an `.exe` alone, so neither the sign-in
    /// nor a turn finds it; a batch file would also be refused the multi-line
    /// prompt a turn passes. The launcher only runs the native program in npm's
    /// package, so that program is started instead. Elsewhere npm links the
    /// program under its own name, which the search finds first, and this
    /// answers `None` — as it does for a launcher whose package is not beside
    /// it, which is then left to fail by name the way a missing program does.
    #[must_use]
    pub fn program_behind_launcher(&self, path: &OsStr) -> Option<PathBuf> {
        let relative = self.npm_program?;
        let native = format!("{}{}", self.program, std::env::consts::EXE_SUFFIX);
        let launcher = format!("{}.cmd", self.program);
        let mut behind = None;
        for directory in std::env::split_paths(path) {
            if directory.join(&native).is_file() {
                return None;
            }
            if behind.is_none() && directory.join(&launcher).is_file() {
                behind = Some(directory.join(relative)).filter(|program| program.is_file());
            }
        }
        behind
    }

    /// The program to start for this harness under a search path: the one
    /// behind npm's launcher where that is all the search finds, and otherwise
    /// the program by its own name, for the operating system to find.
    #[must_use]
    pub fn program_on(&self, path: &OsStr) -> PathBuf {
        self.program_behind_launcher(path)
            .unwrap_or_else(|| PathBuf::from(self.program))
    }

    /// The directory this identity keeps its sign-in in, under one state
    /// directory.
    #[must_use]
    pub fn directory(&self, state_dir: &Path) -> PathBuf {
        state_dir.join(HARNESS_DIRECTORY).join(self.identity)
    }

    /// That directory, created where it is not there yet, and readable by its
    /// owner alone whether it was just created or was already there.
    ///
    /// On Unix each level is given mode `0700`. Windows has no modes: a
    /// directory created there carries the access the state directory grants,
    /// so on Windows that directory is what keeps the sign-in private.
    ///
    /// The state directory is the one this program was configured with, which
    /// is resolved where it is configured. Below it, each of the two levels is
    /// created on its own rather than recursively, so neither is ever reached
    /// through a symlink.
    ///
    /// # Errors
    ///
    /// Returns [`std::io::ErrorKind::InvalidInput`] when something other than a
    /// directory is at either level — a symlink included, since a sign-in kept
    /// through one is kept wherever it points — and the operating system's own
    /// error when the state directory is not there, or a level cannot be created
    /// or made private.
    pub fn prepare(&self, state_dir: &Path) -> std::io::Result<PathBuf> {
        let directory = self.directory(state_dir);
        for level in [state_dir.join(HARNESS_DIRECTORY), directory.clone()] {
            real_directory(&level)?;
            // Stated on every preparation rather than trusted: a creation mode
            // is narrowed by the process's own mask, and a directory that was
            // already there may have been widened since. Only its owner can
            // change its mode, so a directory another user owns is refused.
            #[cfg(unix)]
            std::fs::set_permissions(
                &level,
                std::os::unix::fs::PermissionsExt::from_mode(PRIVATE_DIRECTORY),
            )?;
        }
        Ok(directory)
    }

    /// The assignment that points this harness at one directory.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::EnvAssignmentMalformed`] when the directory's
    /// path is not text an environment can carry.
    pub fn assignment(&self, directory: &Path) -> Result<EnvAssignment, ConfigError> {
        EnvAssignment::new(&format!("{}={}", self.config_env, directory.display()))
    }
}

/// The mode each level of a sign-in's directory is kept at, where there are modes.
#[cfg(unix)]
const PRIVATE_DIRECTORY: u32 = 0o700;

/// One directory, created with no access for anybody but its owner where it
/// is not there, and refused where something other than a directory is.
fn real_directory(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => Ok(()),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is something other than a directory", path.display()),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => create_directory(path),
        Err(error) => Err(error),
    }
}

/// Create one directory, with no access for anybody but its owner.
#[cfg(unix)]
fn create_directory(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;

    std::fs::DirBuilder::new()
        .mode(PRIVATE_DIRECTORY)
        .create(path)
}

/// Create one directory, carrying the access its parent grants.
#[cfg(not(unix))]
fn create_directory(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

#[cfg(test)]
mod tests {
    use oneharness_core::io::usage::{CLAUDE_IDENTITY_ENV, CODEX_IDENTITY_ENV};

    use super::{HARNESS_DIRECTORY, HarnessSignIn, SIGN_INS};
    use crate::config::HarnessIdentity;

    /// The table carries the two identities a supervisor is configured with,
    /// each selected by `OneHarness`'s own variable for it.
    #[test]
    fn the_table_carries_claude_code_and_codex_under_oneharnesss_own_variables() {
        let found: Vec<(&str, &str)> = SIGN_INS
            .iter()
            .map(|entry| (entry.identity(), entry.config_env()))
            .collect();

        assert_eq!(
            found,
            vec![
                ("claude-code", CLAUDE_IDENTITY_ENV),
                ("codex", CODEX_IDENTITY_ENV)
            ]
        );
    }

    /// Every identity is one `OneHarness` runs, and the program is the one its
    /// registry names for it — so a registry that renames a program fails here.
    #[test]
    fn every_identity_is_one_oneharness_runs() {
        for entry in &SIGN_INS {
            let spec = oneharness_core::domain::harness::by_id(entry.identity())
                .unwrap_or_else(|| panic!("OneHarness runs no `{}`", entry.identity()));
            assert_eq!(entry.program(), spec.default_bin);
            assert!(
                !entry.arguments().is_empty(),
                "`{}` declares no sign-in",
                entry.identity()
            );
        }
    }

    /// A configured harness is found by its identity, and one outside the
    /// table is not.
    #[test]
    fn a_harness_outside_the_table_has_no_entry() {
        let codex = HarnessIdentity::new("codex").expect("an identity");
        let copilot = HarnessIdentity::new("copilot").expect("an identity");

        assert_eq!(
            HarnessSignIn::of(&codex).map(HarnessSignIn::identity),
            Some("codex")
        );
        assert_eq!(HarnessSignIn::of(&copilot), None);
        assert_eq!(HarnessSignIn::supported(), vec!["claude-code", "codex"]);
    }

    /// Claude Code is asked its own status command and read for `loggedIn`;
    /// Codex declares none, so its sign-in is decided by its turn alone.
    #[test]
    fn claude_code_declares_its_status_command_and_codex_none() {
        let claude = SIGN_INS[0]
            .status_command()
            .expect("Claude Code declares one");
        assert_eq!(claude.arguments(), ["auth", "status", "--json"]);
        assert_eq!(claude.signed_in(r#"{"loggedIn": true}"#), Some(true));
        assert_eq!(
            claude.signed_in("{\"loggedIn\": false, \"authMethod\": \"none\"}\n"),
            Some(false)
        );
        assert_eq!(SIGN_INS[1].status_command(), None);
    }

    /// An answer that is not a JSON object carrying the field as a boolean
    /// says nothing either way, rather than reading as signed out.
    #[test]
    fn an_answer_without_the_field_as_a_boolean_says_nothing() {
        let claude = SIGN_INS[0]
            .status_command()
            .expect("Claude Code declares one");
        for printed in [
            "",
            "Logged in as somebody",
            r#"{"authMethod": "none"}"#,
            r#"{"loggedIn": "yes"}"#,
            r#"[{"loggedIn": true}]"#,
        ] {
            assert_eq!(claude.signed_in(printed), None, "{printed:?}");
        }
    }

    /// The directory is created private under the state directory, and one
    /// already there keeps what it holds and is made private again.
    #[test]
    fn the_directory_is_created_private_under_the_state_directory() {
        let state = std::env::temp_dir().join(format!(
            "printobserver-sign-in-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is past the epoch")
                .as_nanos()
        ));
        let entry = &SIGN_INS[0];
        std::fs::create_dir_all(&state).expect("a state directory");

        let prepared = entry.prepare(&state).expect("the directory is created");

        assert_eq!(prepared, state.join(HARNESS_DIRECTORY).join("claude-code"));
        assert!(prepared.is_dir(), "no directory was created");
        #[cfg(unix)]
        {
            let mode = mode_of(&prepared);
            assert_eq!(mode, 0o700, "the directory is mode {mode:o}");
        }

        std::fs::write(prepared.join("signed-in"), "kept").expect("the directory is writable");
        #[cfg(unix)]
        std::fs::set_permissions(
            &prepared,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .expect("the directory is widened");
        let again = entry.prepare(&state).expect("the directory is there");
        #[cfg(unix)]
        {
            let narrowed = mode_of(&again);
            assert_eq!(
                narrowed, 0o700,
                "a widened directory was left mode {narrowed:o}"
            );
        }
        let kept = std::fs::read_to_string(again.join("signed-in"));
        let assigned = entry.assignment(&again).map(|found| found.to_string());

        // A symlink where a directory belongs is refused rather than followed.
        let elsewhere = state.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("a directory to point at");
        std::fs::create_dir_all(state.join(HARNESS_DIRECTORY)).expect("the harness level");
        link_directory(&elsewhere, &SIGN_INS[1].directory(&state));
        let through_a_symlink = SIGN_INS[1].prepare(&state).map_err(|error| error.kind());

        // And one at the level every harness's directory is kept in.
        let linked_state = state.join("linked-state");
        std::fs::create_dir_all(&linked_state).expect("a second state directory");
        link_directory(&elsewhere, &linked_state.join(HARNESS_DIRECTORY));
        let through_a_linked_level = entry.prepare(&linked_state).map_err(|error| error.kind());
        std::fs::remove_dir_all(&state).expect("the state directory is removable");

        assert_eq!(kept.expect("what it held is kept"), "kept");
        assert_eq!(
            through_a_symlink,
            Err(std::io::ErrorKind::InvalidInput),
            "a symlink in the directory's place was prepared"
        );
        assert_eq!(
            through_a_linked_level,
            Err(std::io::ErrorKind::InvalidInput),
            "a symlink in the harness level's place was followed"
        );
        assert_eq!(
            assigned.expect("an assignment"),
            format!("{CLAUDE_IDENTITY_ENV}={}", again.display())
        );
    }

    /// A directory's permission bits.
    #[cfg(unix)]
    fn mode_of(path: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;

        std::fs::metadata(path)
            .expect("the directory is there")
            .permissions()
            .mode()
            & 0o777
    }

    /// A symbolic link to a directory, the way this platform makes one.
    fn link_directory(target: &std::path::Path, link: &std::path::Path) {
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(target, link);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(target, link);
        linked.expect("a symlink where a directory belongs");
    }
}
