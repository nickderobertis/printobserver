//! The refusals a caller reaches before any request is made.
//!
//! Everything here drives the compiled program as a subprocess, the way a user
//! does. What it is about is the two things that happen on this host — reading
//! the arguments and reading the configuration — so nothing here needs a
//! server, and every journey that does is `tests/journeys.rs`.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;

#[path = "support/unreachable.rs"]
mod unreachable;

use unreachable::Unreachable;

use printobserver::failure::Exit;
use printobserver::surface::{MAX_DURATION_SECONDS, MIN_DURATION_SECONDS};

/// A print this system could have minted.
const A_PRINT: &str = "01a08000-0000-7000-8000-000000000001";

/// One invocation of the built program, under an environment configuring
/// nothing, and everything it said.
fn run(arguments: &[&str]) -> (Option<i32>, String) {
    running(arguments, &[])
}

/// One invocation of the built program under the environment given.
fn running(arguments: &[&str], environment: &[(&str, &str)]) -> (Option<i32>, String) {
    let home = tempfile::TempDir::new().expect("an invocation's own configuration home");
    let mut process = Command::new(env!("CARGO_BIN_EXE_printobserver"));
    for name in ["HOME", "XDG_CONFIG_HOME", "APPDATA", "LOCALAPPDATA"] {
        process.env(name, home.path());
    }
    process
        .args(arguments)
        .env_remove("PRINTOBSERVER_SERVER")
        .env_remove("PRINTOBSERVER_CREDENTIAL");
    for (name, value) in environment {
        process.env(name, value);
    }
    let output = process
        .output()
        .expect("the built `printobserver` binary should be spawnable");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr),
    )
}

/// An address no supervisor can be answering at: port zero on IPv4 loopback.
///
/// Nothing can listen on port zero — a listener asking for it is handed some
/// other port — so nothing is held and nothing can come to take it, however
/// many listeners the suite binds beside it. Connecting there fails on every
/// host: refused on Linux, and refused before any packet is sent on Darwin and
/// Windows, where port zero is no address to connect to.
fn nothing_listening() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// An address handed out as unreachable stays unreachable for the whole of its
/// use while listeners come and go beside it, each bound the way a standard
/// listener binds — `SO_REUSEADDR` where the platform sets it — and asked for
/// that very address: none of them can come to be listening there, so every
/// connection to it fails and the program reports every run as unreachable.
#[test]
fn an_unreachable_address_stays_unreachable_while_listeners_come_and_go() {
    stays_unreachable_while_listeners_come_and_go(nothing_listening());
}

/// The address the tracing suites hand out as unreachable holds the same way:
/// port zero off Windows, and on Windows a port its helper holds and never
/// releases, which no listener asking for port zero is handed and no standard
/// listener asking for that port can bind.
#[test]
fn the_tracing_suites_unreachable_address_stays_unreachable_while_listeners_come_and_go() {
    let held = Unreachable::held();
    stays_unreachable_while_listeners_come_and_go(held.address());
}

/// The fewest listeners each side of the race binds, and the fewest runs of the
/// program made while they come and go.
const LISTENERS_BOUND: usize = 200;
const RUNS_MADE: usize = 3;

/// How long the binding side waits between one listener closing and the next
/// opening.
///
/// The claim is about which port the operating system hands a listener, which
/// is the same on the first bind as on the thousandth, so nothing is proven by
/// binding faster than the program runs beside it. What a faster rate does is
/// spend sockets: back to back, the binds run thousands a second beside every
/// other suite's connections, and a Windows host refuses a bind with
/// `WSAENOBUFS` once its socket buffers are spent — a refusal that says nothing
/// about `nowhere`. Paced, the side keeps one listener of each kind open at a
/// time and binds a few hundred a second, while still opening and closing
/// listeners throughout every run.
const BETWEEN_LISTENERS: std::time::Duration = std::time::Duration::from_millis(2);

/// Bind standard listeners at `nowhere` and on ephemeral ports while the
/// program and plain connections are pointed at `nowhere`, and require that no
/// listener came to be listening there and every run was reported unreachable.
///
/// Listeners keep coming and going until at least [`LISTENERS_BOUND`] of each
/// kind have been bound and the program has run [`RUNS_MADE`] times beside
/// them, so every run overlaps listeners opening and closing.
fn stays_unreachable_while_listeners_come_and_go(nowhere: SocketAddr) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let server = format!("http://{nowhere}");
    let bound = Arc::new(AtomicUsize::new(0));
    let enough = Arc::new(AtomicBool::new(false));
    let binding = {
        let bound = Arc::clone(&bound);
        let enough = Arc::clone(&enough);
        std::thread::spawn(move || {
            while !enough.load(Ordering::Acquire) {
                {
                    let ephemeral =
                        TcpListener::bind("127.0.0.1:0").expect("an ephemeral listener binds");
                    let handed = ephemeral.local_addr().expect("the listener's address");
                    assert_ne!(
                        handed, nowhere,
                        "an ephemeral listener was handed {nowhere}"
                    );
                    match TcpListener::bind(nowhere) {
                        Ok(asked) => {
                            let listening = asked.local_addr().expect("the listener's address");
                            assert_ne!(
                                listening, nowhere,
                                "a listener came to be listening at {nowhere}"
                            );
                        }
                        Err(refused) => assert_eq!(
                            refused.kind(),
                            std::io::ErrorKind::AddrInUse,
                            "binding {nowhere} failed otherwise than as held: {refused}"
                        ),
                    }
                }
                bound.fetch_add(1, Ordering::Release);
                std::thread::sleep(BETWEEN_LISTENERS);
            }
        })
    };
    let mut runs = 0;
    while !binding.is_finished()
        && (runs < RUNS_MADE || bound.load(Ordering::Acquire) < LISTENERS_BOUND)
    {
        assert!(
            TcpStream::connect(nowhere).is_err(),
            "something answered a connection at {nowhere}"
        );
        let (code, said) = running(
            &["status", "--print-id", A_PRINT],
            &[("PRINTOBSERVER_SERVER", &server)],
        );
        assert_eq!(
            code,
            Some(i32::from(Exit::Unreachable.status())),
            "a run against {nowhere} was not reported unreachable: {said}"
        );
        runs += 1;
    }
    enough.store(true, Ordering::Release);
    binding
        .join()
        .expect("no listener came to be listening at the address handed out");
    assert!(
        runs >= RUNS_MADE && bound.load(Ordering::Acquire) >= LISTENERS_BOUND,
        "the race ran {runs} programs beside {} listeners of each kind",
        bound.load(Ordering::Acquire)
    );
}

/// The program prints its surface and exits zero.
#[test]
fn the_installed_command_runs_and_exits_zero() {
    for arguments in [vec![], vec!["--help"]] {
        let (code, said) = run(&arguments);

        assert_eq!(code, Some(0), "`{arguments:?}` exited {code:?}: {said}");
        assert!(
            said.contains("printobserver server --config") || said.contains("printobserver server"),
            "the surface does not name the command that runs the supervisor: {said}"
        );
        assert!(
            said.contains("--json") && said.contains("--config"),
            "the surface does not name the options every command takes: {said}"
        );
    }
}

/// The surface marks exactly the values that may be given more than once, and
/// the program takes one more than once while refusing any other given twice.
///
/// Both runs name a configuration file that is not there, so a run the parser
/// accepted stops at the configuration rather than reaching a server.
#[test]
fn the_repeatable_values_are_marked_in_the_surface_and_taken_more_than_once() {
    let (code, said) = run(&["--help"]);
    assert_eq!(code, Some(0), "{said}");
    let marked: Vec<&str> = said.lines().filter(|line| line.contains("]...")).collect();
    let expected = [
        "printobserver events [--after <value>] [--print-id <value>] [--kinds <value>]... \
         [--exclude-kinds <value>]... [--wait-s <value>]",
        "printobserver printer-history [--kinds <value>]... [--since <value>]",
        "printobserver watch [--after <value>] [--print-id <value>] [--kind <value>]... \
         [--exclude-kind <value>]... [--sample <value>]... [--heartbeat-s <value>]",
    ];
    assert_eq!(
        marked.len(),
        expected.len(),
        "the surface marks other than the repeatable values: {said}"
    );
    for (line, command) in marked.iter().zip(expected) {
        assert!(
            line.contains(command),
            "`{line}` does not mark the repeatable values of `{command}`: {said}"
        );
    }

    let absent = std::env::temp_dir().join("printobserver-no-such-config.toml");
    let absent = absent.display().to_string();
    let (code, said) = run(&[
        "printer-history",
        "--kinds",
        "print_started",
        "--kinds",
        "print_ended",
        "--config",
        &absent,
    ]);
    assert_eq!(
        code,
        Some(i32::from(Exit::Unconfigured.status())),
        "--kinds given twice was not taken: {said}"
    );
    let (code, said) = run(&[
        "printer-history",
        "--limit",
        "1",
        "--limit",
        "2",
        "--config",
        &absent,
    ]);
    assert_eq!(code, Some(i32::from(Exit::Usage.status())), "{said}");
    assert!(said.contains("given twice"), "{said}");
}

/// The program prints its own version and exits zero.
#[test]
fn the_program_prints_its_own_version() {
    let (code, said) = run(&["--version"]);

    assert_eq!(code, Some(0));
    assert!(
        said.contains(env!("CARGO_PKG_VERSION")),
        "the version this program prints is not the one it was built as: {said}"
    );
}

/// An invocation this program does not answer to is refused, naming it.
#[test]
fn an_invocation_this_program_does_not_answer_to_is_refused() {
    for (arguments, named) in [
        (vec!["fly"], "fly"),
        (vec!["server"], "configuration file"),
        (vec!["server", "--fast", "x"], "--fast"),
        (vec!["server", "--config"], "--config"),
        (
            vec!["server", "--config", "one.toml", "--config", "another.toml"],
            "twice",
        ),
        (vec!["status"], "--print-id"),
        (vec!["status", "--print-id"], "takes a value"),
        (vec!["pause", "--print-id", A_PRINT], "--actor"),
        (vec!["context", "--quickly", "x"], "--quickly"),
        (
            vec!["context", "--print-id", A_PRINT, "--print-id", A_PRINT],
            "twice",
        ),
        (
            vec!["context", "--print-id", "a print\r\nGET /elsewhere"],
            "not an identifier this system mints",
        ),
        (
            vec![
                "set-feedrate-factor",
                "--print-id",
                A_PRINT,
                "--actor",
                "operator",
                "--reason",
                "a test is asking",
                "--factor",
                "quickly",
            ],
            "takes a number",
        ),
        (
            vec!["history", "--print-id", A_PRINT, "--limit", "some"],
            "takes a whole number",
        ),
        (
            vec![
                "manifest-set",
                "--print-id",
                A_PRINT,
                "--reason",
                "a test is asking",
                "--manifest-file",
                "/nowhere/at/all.json",
            ],
            "could not be read",
        ),
    ] {
        let (code, said) = run(&arguments);
        assert_eq!(
            code,
            Some(i32::from(Exit::Usage.status())),
            "`{arguments:?}` was accepted: {said}"
        );
        assert!(
            said.contains(named),
            "`{arguments:?}` was refused without naming `{named}`: {said}"
        );
    }
}

/// A duration outside what this program declares is refused where it is asked
/// for.
#[test]
fn a_duration_outside_what_this_program_declares_is_refused() {
    for offered in [
        "0",
        "-1",
        "quickly",
        &(MAX_DURATION_SECONDS + 1).to_string(),
    ] {
        let (code, said) = run(&[
            "set-fan-percent",
            "--print-id",
            A_PRINT,
            "--actor",
            "operator",
            "--reason",
            "a test is asking",
            "--percent",
            "40",
            "--duration-s",
            offered,
        ]);

        assert_eq!(
            code,
            Some(i32::from(Exit::Usage.status())),
            "a duration of `{offered}` was accepted: {said}"
        );
        assert!(
            said.contains("whole number")
                || (said.contains(&MIN_DURATION_SECONDS.to_string())
                    && said.contains(&MAX_DURATION_SECONDS.to_string())),
            "a duration of `{offered}` was refused without saying what is accepted: {said}"
        );
    }
}

/// A program nothing configured says which file to write and what to set.
#[test]
fn a_program_nothing_configured_says_what_to_configure() {
    let (code, said) = run(&["status", "--print-id", A_PRINT]);

    assert_eq!(code, Some(i32::from(Exit::Unconfigured.status())));
    assert!(
        said.contains("PRINTOBSERVER_SERVER") && said.contains("[client]"),
        "the refusal names no way to configure this program: {said}"
    );
}

/// A configuration file this program will not read is refused, naming it.
#[test]
fn a_configuration_file_this_program_will_not_read_is_refused() {
    let root = tempfile::TempDir::new().expect("a journey's own root");
    let unparsable = write(
        root.path(),
        "unparsable.toml",
        "[client]\nthis is not toml\n",
    );
    let addressless = write(
        root.path(),
        "addressless.toml",
        "[client]\ncredential = \"x\"\n",
    );
    let unreachable = write(
        root.path(),
        "unreachable.toml",
        "[client]\nserver = \"http://a-name-rather-than-an-address:1\"\n",
    );
    let empty = write(
        root.path(),
        "empty-credential.toml",
        "[client]\nserver = \"http://127.0.0.1:8420\"\ncredential = \"  \"\n",
    );
    let missing = root.path().join("nowhere.toml");

    for (path, named) in [
        (unparsable, "not a document"),
        (addressless, "has no supervisor to talk to"),
        (unreachable, "is not an address"),
        (empty, "is empty"),
        (missing, "could not be read"),
    ] {
        let (code, said) = run(&[
            "status",
            "--print-id",
            A_PRINT,
            "--config",
            &path.display().to_string(),
        ]);

        assert_eq!(
            code,
            Some(i32::from(Exit::Unconfigured.status())),
            "{} was taken: {said}",
            path.display()
        );
        assert!(
            said.contains(named),
            "{} was refused without saying `{named}`: {said}",
            path.display()
        );
    }
}

/// One configuration file under a root, and its path.
fn write(root: &Path, name: &str, contents: &str) -> std::path::PathBuf {
    let path = root.join(name);
    std::fs::write(&path, contents).expect("a configuration is writable");
    path
}

/// The environment names the server when nothing else does, and wins when
/// something does.
#[test]
fn the_environment_names_the_server_and_wins_over_the_file() {
    let root = tempfile::TempDir::new().expect("a journey's own root");
    let pointed = write(
        root.path(),
        "pointed.toml",
        "[client]\nserver = \"http://127.0.0.1:1\"\n",
    );
    let elsewhere = format!("http://{}", nothing_listening());

    let (code, said) = running(
        &[
            "status",
            "--print-id",
            A_PRINT,
            "--config",
            &pointed.display().to_string(),
        ],
        &[("PRINTOBSERVER_SERVER", &elsewhere)],
    );

    assert_eq!(code, Some(i32::from(Exit::Unreachable.status())));
    assert!(
        said.contains(&elsewhere),
        "the environment did not win over the file: {said}"
    );
}

/// The server's own configuration file configures the clients beside it.
#[test]
fn the_servers_own_configuration_file_configures_a_client() {
    let root = tempfile::TempDir::new().expect("a journey's own root");
    let address = format!("http://{}", nothing_listening());
    let served = write(
        root.path(),
        "config.toml",
        &format!(
            "state_dir = \"/var/lib/printobserver\"\nlisten = \"{}\"\n",
            address.trim_start_matches("http://")
        ),
    );

    let (code, said) = run(&[
        "status",
        "--print-id",
        A_PRINT,
        "--config",
        &served.display().to_string(),
    ]);

    assert_eq!(code, Some(i32::from(Exit::Unreachable.status())));
    assert!(
        said.contains(&address),
        "the address the server was told to listen on did not configure this program: {said}"
    );
}

/// A read of a supervisor that is not there says where it looked and what to
/// do.
///
/// Driven over a read that leaves an optional value out as well as one that has
/// none, because what a command asks for is built from the values it was given
/// rather than from the ones it could have been.
#[test]
fn a_read_of_a_supervisor_that_is_not_there_says_where_it_looked() {
    let address = format!("http://{}", nothing_listening());

    let (code, said) = running(
        &["history", "--print-id", A_PRINT],
        &[("PRINTOBSERVER_SERVER", &address)],
    );
    assert_eq!(code, Some(i32::from(Exit::Unreachable.status())));
    assert!(
        said.contains(&address),
        "the refusal does not say where it looked: {said}"
    );

    let (code, said) = running(
        &["context", "--print-id", A_PRINT],
        &[("PRINTOBSERVER_SERVER", &address)],
    );

    assert_eq!(code, Some(i32::from(Exit::Unreachable.status())));
    assert!(
        said.contains(&address) && said.contains("printobserver server --config"),
        "the refusal does not say where it looked and what to do: {said}"
    );
}

/// An answer this program cannot read is refused rather than printed.
///
/// A truncated answer would hand the supervising agent a document that parses
/// as less than the supervisor said, which is the one thing a read must not do
/// quietly.
#[test]
fn an_answer_this_program_cannot_read_is_refused_rather_than_printed() {
    for (described, answer) in [
        ("an answer with no head at all", "not http at all"),
        (
            "an answer declaring no length",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}",
        ),
        (
            "an answer declaring more than it sent",
            "HTTP/1.1 200 OK\r\nContent-Length: 400\r\n\r\n{}",
        ),
        (
            "an answer with no status",
            "GARBLED\r\nContent-Length: 2\r\n\r\n{}",
        ),
        (
            "an answer that is not a document",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nnope!",
        ),
    ] {
        let address = answering_with(answer);

        let (code, said) = running(
            &["context", "--print-id", A_PRINT],
            &[("PRINTOBSERVER_SERVER", &format!("http://{address}"))],
        );

        assert_ne!(code, Some(0), "{described} was taken: {said}");
        assert!(
            said.starts_with("printobserver:"),
            "{described} was refused with something other than this program's own \
             message: {said}"
        );
        assert!(
            !said.contains("panicked"),
            "{described} panicked rather than being refused: {said}"
        );
    }
}

/// A host answering one fixed thing to every request, for as long as this
/// process runs.
fn answering_with(answer: &'static str) -> std::net::SocketAddr {
    use std::io::{Read as _, Write as _};

    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("the bound address");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream: TcpStream = stream;
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    address
}

/// A configuration that is not there refuses the start, naming the path.
#[test]
fn a_configuration_that_is_not_there_refuses_the_start() {
    let root = tempfile::TempDir::new().expect("a journey's own root");
    let missing = root.path().join("nowhere.toml");

    let (code, said) = run(&["server", "--config", &missing.display().to_string()]);

    assert_ne!(code, Some(0), "the server started with no configuration");
    assert!(
        said.contains("nowhere.toml"),
        "the refusal does not name the configuration: {said}"
    );
}
