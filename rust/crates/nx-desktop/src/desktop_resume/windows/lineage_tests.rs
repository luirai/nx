//! Real, private Windows process tree. Only the packaged image layout is substituted.
use super::*;
use std::io::Write;
use std::process::{Child, Command, Stdio};

thread_local! {
    static ROLES: std::cell::RefCell<Vec<(u32, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
    static ENDPOINTS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn fixture_image(pid: u32, path: &Path) -> Option<PathBuf> {
    if !same_image(path, &std::env::current_exe().ok()?) {
        return None;
    }
    ROLES.with_borrow(|roles| {
        roles
            .iter()
            .find(|r| r.0 == pid)
            .map(|r| Path::new(r"d:\fixture\app").join(r.1))
    })
}

fn spawn(role: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "desktop_resume::windows::lineage_tests::fixture_process",
            "--nocapture",
        ])
        .env("NX_LINEAGE_ROLE", role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn fixture_process() {
    let Ok(role) = std::env::var("NX_LINEAGE_ROLE") else {
        return;
    };
    // Each role owns a real pipe so the parent can check the kernel-reported
    // PID for self, immediate parent and unrelated sibling independently.
    let (path, _server) = server();
    let mut leaf = (role == "utility").then(|| spawn("writer"));
    if let Some(child) = &mut leaf {
        println!("leaf={}", child_pipe(child).display());
        println!("writer={}", child.id());
    }
    println!("endpoint={}", path.display());
    std::io::stdout().flush().unwrap();
    let _ = std::io::stdin().read(&mut [0]);
    if let Some(child) = &mut leaf {
        child.wait().unwrap();
    }
}

fn child_pipe(child: &mut Child) -> PathBuf {
    BufReader::new(child.stdout.as_mut().unwrap())
        .lines()
        .map(Result::unwrap)
        .find_map(|line| {
            line.split_once("endpoint=")
                .map(|(_, path)| PathBuf::from(path))
        })
        .unwrap()
}

pub(crate) struct Tree {
    endpoints: [PathBuf; 2],
    utility: Child,
    pub(crate) writer: u32,
    pub(crate) runtime: String,
    pub(crate) birth: i64,
}
impl Drop for Tree {
    fn drop(&mut self) {
        ROLES.with_borrow_mut(Vec::clear);
        let _ = self.utility.wait();
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn ConnectNamedPipe(handle: Handle, op: Handle) -> i32;
    fn CreateNamedPipeW(
        name: *const u16,
        open: u32,
        mode: u32,
        count: u32,
        out: u32,
        input: u32,
        timeout: u32,
        attrs: Handle,
    ) -> Handle;
}

pub(super) fn private_endpoint(path: &Path) -> bool {
    ENDPOINTS.with_borrow(|pipes| pipes.iter().any(|p| p == path))
}

fn server() -> (PathBuf, File) {
    let path = format!(
        r"\\.\pipe\codex-app-tools-{}-1111-2222-3333-{}",
        nx_vault::random_hex(4),
        nx_vault::random_hex(6)
    );
    let name: Vec<_> = path.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated local pipe name. Own the first and only server instance.
    unsafe {
        let raw = CreateNamedPipeW(
            name.as_ptr(),
            0x80003,
            8,
            1,
            16384,
            16384,
            0,
            std::ptr::null_mut(),
        );
        assert_ne!(raw as isize, -1);
        ENDPOINTS.with_borrow_mut(|pipes| pipes.push(path.clone().into()));
        (path.into(), File::from_raw_handle(raw))
    }
}

impl Tree {
    pub(crate) fn new() -> Self {
        let mut utility = spawn("utility");
        let mut lines = BufReader::new(utility.stdout.as_mut().unwrap())
            .lines()
            .map(Result::unwrap);
        let mut value = |key: &str| {
            lines
                .find_map(|line| line.split_once(key).map(|(_, s)| s.to_owned()))
                .unwrap()
        };
        let leaf = value("leaf=");
        let writer = value("writer=").parse().unwrap();
        let endpoints = [leaf.into(), value("endpoint=").into()];
        let root = std::process::id();
        ROLES.with_borrow_mut(|roles| {
            roles.extend([
                (root, "chatgpt.exe"),
                (utility.id(), "chatgpt.exe"),
                (writer, r"resources\codex.exe"),
            ])
        });
        let birth = DesktopProcess::open(root, local_logon().unwrap())
            .unwrap()
            .birth();
        let (pipe, worker) = connect(writer, birth, None);
        let runtime = pipe.generation();
        assert_eq!(runtime, format!("{root}:{birth}"));
        drop(pipe);
        assert_eq!(worker.join().unwrap(), 0);
        Self {
            utility,
            endpoints,
            writer,
            runtime,
            birth,
        }
    }
}

#[test]
fn ultra_cut1_two_pipes_health_and_exact_target() {
    let tree = Tree::new();
    let writer = (tree.writer, tree.writer_started());
    let responders = [server(), server()]
        .map(|(_, file)| std::thread::spawn(move || serve(file, CATALOG, None)));
    // Each server accepts one connection. Both must be usable, and discovery
    // must leave the second one untouched once it finds a healthy catalog.
    for _ in 0..2 {
        assert!(desktop_runtime(writer.0, writer.1));
    }
    for worker in responders {
        assert_eq!(worker.join().unwrap(), 0);
    }
    for with_writer in [true, false] {
        for both in [false, true] {
            let (a, first) = server();
            let (b, second) = server();
            let name = |p: &Path| {
                p.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .strip_prefix("codex-app-tools-")
                    .unwrap()
                    .to_owned()
            };
            let thread = name(&a);
            let turn = name(&b);
            let response = |last: &str| {
                Json::parse(&format!(
                r#"{{"thread":{{"id":"{thread}","kind":"codex","status":{{"type":"active"}}}},"turns":[{{"id":"{last}","status":"inProgress"}}]}}"#
            )).unwrap()
            };
            let workers = [
                (first, response(if both { &turn } else { "other" })),
                (second, response(&turn)),
            ]
            .map(|(file, doc)| std::thread::spawn(move || serve(file, CATALOG, Some(doc))));
            let selected = Pipe::discover(
                0,
                bridge_deadline(),
                with_writer.then_some(writer),
                None,
                Probe::Target {
                    source: &thread,
                    thread: &thread,
                    turn: &turn,
                    check: Check::Running,
                },
            );
            if both {
                assert_eq!(selected.err(), Some("ambiguous_writer"));
            } else {
                let pipe = selected.unwrap();
                assert_eq!(pipe.generation(), tree.runtime);
                let owners =
                    pipe.generations([tree.writer, std::process::id()].into_iter(), writer.1);
                assert_eq!(owners.len(), 1);
                assert_eq!((owners[0].0, owners[0].1 / 1000), writer);
            }
            for worker in workers {
                assert_eq!(worker.join().unwrap(), 0);
            }
        }
    }
}

fn bridge_writer(
    pid: u32,
    started: i64,
    commit: i64,
    generation: &str,
) -> Result<(), &'static str> {
    let server = generation
        .split_once(':')
        .and_then(|(pid, _)| pid.parse::<u32>().ok())
        .ok_or("writer_generation_mismatch")?;
    let pinned = DesktopProcess::open(server, local_logon().ok_or("writer_process_mismatch")?)
        .ok_or("writer_process_mismatch")?;
    if pinned.generation() != generation {
        return Err("writer_generation_mismatch");
    }
    lineage(pid, started, commit, &pinned).map(drop)
}

#[test]
fn lineage_three_levels() {
    let tree = Tree::new();
    let started = DesktopProcess::open(tree.writer, local_logon().unwrap())
        .unwrap()
        .birth()
        / 1000;
    let (_path, file) = server();
    assert!(!desktop_runtime(tree.writer, started));
    drop(file);
    let (_, file) = server();
    let worker = std::thread::spawn(move || serve(file, CATALOG, None));
    assert!(desktop_runtime(tree.writer, started));
    assert_eq!(worker.join().unwrap(), 0);
    assert!(bridge_writer(tree.writer, started, tree.birth, &tree.runtime).is_ok());
}

// The server runs in the grandparent. The only paths passed to discovery
// are private instances created by this fixture, never an installed host.
const CATALOG: &str = r#"{"tools":[
    {"namespace":"codex_app","name":"read_thread","inputSchema":{"properties":{"threadId":{},"includeTurns":{"type":"boolean"}}}},
    {"namespace":"codex_app","name":"send_message_to_thread","inputSchema":{"properties":{"threadId":{},"prompt":{},"hostId":{}}}}
]}"#;

fn serve(file: File, catalog: &str, ack: Option<Json>) -> usize {
    serve_replies(file, catalog, ack.into_iter())
}

fn serve_replies(mut file: File, catalog: &str, mut replies: impl Iterator<Item = Json>) -> usize {
    // SAFETY: synchronous server handle. The client can win the connect race.
    if unsafe { ConnectNamedPipe(file.as_raw_handle(), std::ptr::null_mut()) } == 0 {
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(535));
    }
    let mut sends = 0;
    let mut header = [0; 4];
    while file.read_exact(&mut header).is_ok() {
        let len = u32::from_le_bytes(header);
        assert!(len < 65536);
        let mut body = vec![0; len as usize];
        file.read_exact(&mut body).unwrap();
        let rpc = Json::parse_bytes(&body).unwrap();
        let result = match rpc.str_at("method").unwrap() {
            "tools/list" => {
                assert_eq!(rpc.int_at("id"), Some(1));
                Json::parse(catalog).unwrap()
            }
            "tools/call" => {
                let ack = replies.next().expect("unexpected additional tool call");
                let params = rpc.get("params").unwrap();
                let args = params.get("arguments").unwrap();
                match params.str_at("tool").unwrap() {
                    "read_thread" => {
                        assert_eq!(args.bool_at("includeTurns"), Some(true));
                        assert_eq!(args.as_object().unwrap().len(), 2);
                    }
                    "send_message_to_thread" => {
                        sends += 1;
                        assert_eq!(args.str_at("threadId"), ack.str_at("threadId"));
                        assert!(!args.contains_key("expectedTurnId"));
                    }
                    _ => panic!("unexpected tool"),
                }
                super::super::tests::Reply(Some(ack))
                    .request("tools/call", Json::Null)
                    .unwrap()
            }
            _ => panic!("unexpected method"),
        };
        let reply = Json::object([
            ("id", rpc.get("id").unwrap().clone()),
            ("jsonrpc", "2.0".into()),
            ("result", result),
        ])
        .to_bytes()
        .unwrap();
        file.write_all(&(reply.len() as u32).to_le_bytes()).unwrap();
        file.write_all(&reply).unwrap();
    }
    sends
}

fn connect(
    writer: u32,
    commit: i64,
    reply: Option<Json>,
) -> (Pipe<'static>, std::thread::JoinHandle<usize>) {
    let (_path, file) = server();
    let handle = std::thread::spawn(move || serve(file, CATALOG, reply));
    let start = local_process(writer).unwrap().1 / 1000;
    let pipe = Pipe::discover_until(commit, bridge_deadline(), Some((writer, start))).unwrap();
    (pipe, handle)
}

impl Tree {
    pub(crate) fn writer_started(&self) -> i64 {
        local_process(self.writer).unwrap().1 / 1000
    }

    pub(crate) fn live_turn(
        &self,
        reader: &OrcaRead,
        thread: &str,
        turn: &str,
        started: i64,
        deadline: Instant,
    ) -> Result<(), &'static str> {
        let (_path, file) = server();
        let response = Json::parse(&format!(
            r#"{{"thread":{{"id":"{thread}","kind":"codex","status":{{"type":"active"}}}},"turns":[{{"id":"{turn}","status":"inProgress"}}]}}"#
        )).unwrap();
        let worker = std::thread::spawn(move || serve(file, CATALOG, Some(response)));
        let result = live_on_bridge(reader, thread, turn, Some(self.writer), started, deadline);
        assert_eq!(worker.join().unwrap(), 0);
        result
    }

    pub(crate) fn dispatch(
        &self,
        ledger: &mut ContinuationStore,
        reserved: &Attempt,
        ack: Json,
        source: &str,
        now: i64,
    ) -> usize {
        let (mut pipe, worker) = connect(self.writer, self.birth, Some(ack));
        assert_eq!(pipe.generation(), self.runtime);
        let mode = send_mode(pipe.catalog()).unwrap();
        let pending = exec::change(ledger, reserved, now, Attempt::begin)
            .unwrap()
            .unwrap();
        let result = send_pending(ledger, &pending, &mut pipe, source, "继续", now, mode).unwrap();
        assert_eq!(result.state(), State::Finished);
        drop(pipe);
        worker.join().unwrap()
    }
}

#[test]
fn foreground_and_not_loaded_share_one_private_pipe() {
    let tree = Tree::new();
    let (_, file) = server();
    let targets = [("front", "idle"), ("back", "notLoaded")];
    let next = "bbbbbbbb-1111-2222-3333-444444444444";
    let worker = std::thread::spawn(move || {
        let replies=targets.into_iter().flat_map(|(id,state)|[
            Json::parse(&format!(r#"{{"thread":{{"id":"{id}","kind":"codex","hostId":"local","status":{{"type":"{state}"}}}},"turns":[{{"id":"old","status":"failed"}}]}}"#)).unwrap(),
            Json::object([("threadId",id.into()),("turnId",next.into())]),
        ]);
        serve_replies(file, CATALOG, replies)
    });
    let cancel = AtomicBool::new(false);
    let mut pipes = Pipe::catalogs(tree.birth, bridge_deadline(), &cancel).unwrap();
    assert_eq!(pipes.len(), 1);
    for (id, _) in targets {
        let index = select_target(
            &mut pipes,
            "source",
            id,
            "old",
            Check::Quota,
            bridge_deadline(),
        )
        .unwrap();
        let pipe = &mut pipes[index];
        let mode = pipe.mode().unwrap();
        pipe.set_deadline(bridge_deadline());
        assert_eq!(
            send(pipe, "source", id, "old", "继续", id, mode).as_deref(),
            Some(next)
        );
    }
    assert_eq!(pipes[0].sequence, 5);
    drop(pipes);
    assert_eq!(worker.join().unwrap(), 2);
}

#[test]
fn lineage_pipe_filters_and_deadlines() {
    let tree = Tree::new();
    let (path, server_handle) = server();
    let gone = path.with_extension("closed");
    let selected = Pipe::select([Ok(gone), Ok(path)].into_iter(), 0, bridge_deadline(), None);
    assert!(selected.is_ok());
    drop((selected, server_handle));
    let select = |paths: Vec<PathBuf>, commit, until| {
        Pipe::select(paths.into_iter().map(Ok), commit, until, None).err()
    };
    assert_eq!(
        select(vec![], 0, bridge_deadline()),
        Some("zero_candidates")
    );
    // With neither a writer nor an exact target, choosing a sender is ambiguous.
    let (a, _a) = server();
    let (b, _b) = server();
    assert_eq!(
        select(vec![a, b], 0, bridge_deadline()),
        Some("multiple_candidates")
    );
    drop((_a, _b));
    let (a, _a) = server();
    assert_eq!(
        select(vec![a], tree.birth + 1, bridge_deadline()),
        Some("server_generation")
    );
    drop(_a);
    let mut foreign = spawn("foreign");
    let untrusted = child_pipe(&mut foreign);
    assert_eq!(
        select(vec![untrusted], 0, bridge_deadline()),
        Some("server_identity")
    );
    foreign.wait().unwrap();
    let (_path, file) = server();
    let worker = std::thread::spawn(move || serve(file, r#"{"tools":[]}"#, None));
    assert_eq!(
        Pipe::discover_until(0, bridge_deadline(), None).err(),
        Some("catalog")
    );
    assert_eq!(worker.join().unwrap(), 0);
    for _ in 0..2 {
        let (_path, _file) = server();
        assert_eq!(
            Pipe::discover_until(0, Instant::now() + Duration::from_millis(50), None).err(),
            Some("timeout")
        );
    }
    for (response, expected) in [
        (
            r#"{"thread":{"id":"id","kind":"codex","status":{"type":"active"}},"turns":[{"id":"turn","status":"inProgress"}]}"#,
            Ok(()),
        ),
        (
            r#"{"thread":{"id":"id","kind":"codex","status":{"type":"active"}}}"#,
            Err("response_shape"),
        ),
        (
            r#"{"thread":{"id":"id","kind":"codex","status":{"type":"active","activeFlags":["waitingOnApproval"]}},"turns":[{"id":"turn","status":"inProgress"}]}"#,
            Err("turn_inactive"),
        ),
    ] {
        let (mut pipe, worker) = connect(tree.writer, 0, Some(Json::parse(response).unwrap()));
        assert_eq!(
            check_state(&mut pipe, "id", "id", "turn", Check::Running),
            expected
        );
        drop(pipe);
        assert_eq!(worker.join().unwrap(), 0);
    }
}

#[test]
fn lineage_self_parent_sibling_generation_and_image() {
    let tree = Tree::new();
    let logon = local_logon().unwrap();
    let writer = DesktopProcess::open(tree.writer, logon).unwrap();
    let parent = DesktopProcess::open(tree.utility.id(), logon).unwrap();
    let started = writer.birth() / 1000;
    for (anchor, path) in [&writer, &parent].into_iter().zip(&tree.endpoints) {
        let pipe = Pipe::select(
            std::iter::once(Ok(path.clone())),
            tree.birth,
            bridge_deadline(),
            Some((writer.pid, started)),
        )
        .unwrap();
        assert_eq!(pipe.generation(), anchor.generation());
        assert!(bridge_writer(writer.pid, started, tree.birth, &pipe.generation()).is_ok());
        assert_eq!(
            bridge_writer(
                writer.pid,
                started,
                tree.birth,
                &format!("{}:{}", anchor.pid, anchor.birth() + 1)
            ),
            Err("writer_generation_mismatch")
        );
    }
    assert!(bridge_writer(writer.pid, started - 1, tree.birth, &tree.runtime).is_err());
    assert!(bridge_writer(writer.pid, started, tree.birth + 1, &tree.runtime).is_err());
    let mut sibling = spawn("sibling");
    ROLES.with_borrow_mut(|roles| roles.push((sibling.id(), "chatgpt.exe")));
    let other = DesktopProcess::open(sibling.id(), logon).unwrap();
    let sibling_path = child_pipe(&mut sibling);
    let (ours, _file) = server();
    let selected = Pipe::select(
        [Ok(sibling_path), Ok(ours)].into_iter(),
        0,
        bridge_deadline(),
        Some((writer.pid, started)),
    )
    .unwrap();
    assert_eq!(selected.generation(), tree.runtime);
    assert!(bridge_writer(writer.pid, started + 5, 0, &other.generation()).is_err());
    sibling.wait().unwrap();
    assert!(!other.alive());
    ROLES.with_borrow_mut(|roles| roles[1].1 = r"d:\different\app\chatgpt.exe");
    assert!(bridge_writer(tree.writer, started, 0, &tree.runtime).is_err());
    let session = crate::ports::win_desktop::current_session_id().unwrap();
    assert!(in_session(tree.writer, session));
    assert!(!in_session(tree.writer, session ^ 1));
    assert!(DesktopProcess::open(tree.writer, [logon[0] ^ 1, logon[1]]).is_none());
    ROLES.with_borrow_mut(|roles| roles.clear());
    assert!(bridge_writer(tree.writer, started, 0, &tree.runtime).is_err());
}
