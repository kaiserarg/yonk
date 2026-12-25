//! What a command read and wrote, from an `strace` log.
//!
//! The log is `strace -f -q -y -e trace=`[`SYSCALLS`] output: one line per
//! system call, each prefixed with the pid. [`parse`] replays it in order and
//! keeps the first use of every path, because a file the command wrote itself
//! before reading it is not an input.
//!
//! The rule everywhere here: whatever this module does not understand makes
//! the trace unusable ([`Trace::problems`]), never quietly incomplete. A missed
//! input would later skip a command that should have run.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, BufRead};
use std::path::{Component, Path, PathBuf};

/// The system calls to trace: all that take a path, plus directory reads,
/// working directories, processes and the ways to reach other machines.
pub const SYSCALLS: &str = "%file,getdents,getdents64,fchdir,fork,vfork,clone,clone3,\
                            connect,bind,getsockname,sendto,sendmsg,sendmmsg,io_uring_setup";

/// How the command used a path before writing to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Access {
    /// The path did not exist when the command first looked.
    pub missing: bool,
    /// The names in the directory were read.
    pub listed: bool,
    /// The file was executed.
    pub executed: bool,
}

/// What a traced command did.
#[derive(Debug, Default)]
pub struct Trace {
    /// Paths (absolute) read or looked for before the command wrote them.
    pub inputs: BTreeMap<PathBuf, Access>,
    /// Paths the command created, changed or renamed something to.
    pub written: BTreeSet<PathBuf>,
    /// Paths that existed before the command and that it removed or moved.
    pub removed: BTreeSet<PathBuf>,
    /// Every file it executed, its own included.
    pub executed: BTreeSet<PathBuf>,
    /// Files of its own that it executed and then read: scripts.
    pub own_scripts: BTreeSet<PathBuf>,
    /// Where it connected outside its own processes, e.g. `10.0.0.1:443`.
    pub network: BTreeSet<String>,
    /// Why the trace can't be trusted to be complete; empty when it can.
    pub problems: BTreeSet<String>,
}

/// Parse the log of a command that started in `cwd`.
pub fn parse(mut log: impl BufRead, cwd: &Path) -> io::Result<Trace> {
    let mut p = Parser {
        start: cwd.to_path_buf(),
        ..Parser::default()
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        if log.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        while line.last() == Some(&b'\n') {
            line.pop();
        }
        // strace escapes everything that is not printable ASCII.
        match std::str::from_utf8(&line) {
            Ok(l) => p.line(l),
            Err(_) => p.problem("a line of the trace is not text"),
        }
    }
    Ok(p.finish())
}

#[derive(Default)]
struct Parser {
    start: PathBuf,
    /// Which entry of `dirs` each thread uses; threads of a process share one.
    cwd: HashMap<u32, usize>,
    /// Working directories.
    dirs: Vec<PathBuf>,
    /// Calls printed as `<unfinished ...>`, by thread.
    pending: HashMap<u32, String>,
    /// Lines of threads whose parent is not known yet.
    early: HashMap<u32, Vec<String>>,
    /// Directories the command created: nothing under them is an input.
    created_dirs: HashSet<PathBuf>,
    /// Symbolic links it made, and what they lead to.
    links: Vec<(PathBuf, PathBuf)>,
    /// Files it opened for writing that may have been there before.
    maybe_old: HashSet<PathBuf>,
    /// Loopback ports the command itself listens on.
    own_ports: HashSet<u16>,
    /// Loopback ports it connected to.
    loopback: BTreeSet<u16>,
    /// Socket files it bound.
    own_sockets: HashSet<String>,
    seen_any: bool,
    out: Trace,
}

/// The result of a call.
enum Ret<'a> {
    Ok(&'a str),
    Err(&'a str),
    /// `?`: the process died in the call.
    Unknown,
}

impl Parser {
    fn problem(&mut self, what: impl Into<String>) {
        // A handful is enough to explain; a broken trace can have millions.
        if self.out.problems.len() < 8 {
            self.out.problems.insert(what.into());
        }
    }

    fn line(&mut self, line: &str) {
        let Some((pid, rest)) = split_pid(line) else {
            if !line.trim().is_empty() {
                self.problem(format!("unreadable trace line: {}", clip(line)));
            }
            return;
        };
        if !self.seen_any {
            self.seen_any = true;
            self.dirs.push(self.start.clone());
            self.cwd.insert(pid, 0);
        }
        if !self.cwd.contains_key(&pid) {
            // A child can run before the call that made it returns. Hold its
            // lines until then: its working directory is its parent's.
            self.early.entry(pid).or_default().push(line.to_string());
            return;
        }
        if rest.starts_with("+++") {
            self.cwd.remove(&pid);
            self.pending.remove(&pid);
            return;
        }
        if rest.starts_with("---") {
            return;
        }
        if let Some(start) = rest.strip_suffix("<unfinished ...>") {
            self.pending.insert(pid, start.trim_end().to_string());
            return;
        }
        if let Some(after) = rest.strip_prefix("<... ") {
            let resumed = after.split_once(" resumed>").map(|(_, r)| r);
            match (self.pending.remove(&pid), resumed) {
                (Some(start), Some(end)) => self.call(pid, &format!("{start}{end}")),
                _ => self.problem(format!("unreadable trace line: {}", clip(line))),
            }
            return;
        }
        self.call(pid, rest);
    }

    fn start_in(&mut self, pid: u32, dir: usize, shares: bool) {
        let dir = if shares {
            dir
        } else {
            self.dirs.push(self.dirs[dir].clone());
            self.dirs.len() - 1
        };
        self.cwd.insert(pid, dir);
    }

    fn set_dir(&mut self, pid: u32, dir: PathBuf) {
        let i = self.cwd[&pid];
        if self.dirs[i] != dir {
            self.dirs[i] = dir;
        }
    }

    fn call(&mut self, pid: u32, text: &str) {
        let Some((name, args, ret)) = split_call(text) else {
            self.problem(format!("unreadable system call: {}", clip(text)));
            return;
        };
        // `AT_FDCWD</dir>` names the thread's working directory outright.
        if let Some(dir) = args
            .iter()
            .find_map(|a| a.strip_prefix("AT_FDCWD"))
            .and_then(fd_path)
        {
            self.set_dir(pid, dir);
        }
        let ok = matches!(ret, Ret::Ok(_));
        match name {
            "open" | "creat" | "openat" | "openat2" => self.open(pid, name, &args, &ret),
            "execve" => self.look(pid, None, args.first(), &ret, true),
            "execveat" => self.look(pid, args.first(), args.get(1), &ret, true),
            "stat" | "lstat" | "stat64" | "lstat64" | "access" | "readlink" | "getxattr"
            | "lgetxattr" | "listxattr" | "llistxattr" | "oldstat" | "oldlstat" => {
                self.look(pid, None, args.first(), &ret, false)
            }
            "newfstatat" | "fstatat64" | "statx" | "faccessat" | "faccessat2" | "readlinkat"
            | "name_to_handle_at" => self.look(pid, args.first(), args.get(1), &ret, false),
            "inotify_add_watch" => self.look(pid, None, args.get(1), &ret, false),
            "chdir" => {
                self.look(pid, None, args.first(), &ret, false);
                if ok {
                    match args.first().and_then(|a| self.resolve(pid, None, a)) {
                        Some(dir) => self.set_dir(pid, dir),
                        None => self.problem("an unreadable working directory"),
                    }
                }
            }
            "fchdir" => {
                if ok {
                    match args
                        .first()
                        .and_then(|a| fd_path(a.trim_start_matches(digit)))
                    {
                        Some(dir) => self.set_dir(pid, dir),
                        None => self.problem("an unreadable working directory"),
                    }
                }
            }
            "getdents" | "getdents64" => {
                if ok {
                    match args
                        .first()
                        .and_then(|a| fd_path(a.trim_start_matches(digit)))
                    {
                        Some(dir) => self.input(dir, |a| a.listed = true),
                        None => self.problem("an unreadable directory listing"),
                    }
                }
            }
            "fork" | "vfork" | "clone" | "clone3" => {
                if args.iter().any(|a| a.contains("CLONE_UNTRACED")) {
                    self.problem("it started a process that can't be traced");
                }
                if let Ret::Ok(child) = ret {
                    let child: String = child.chars().take_while(char::is_ascii_digit).collect();
                    if let Ok(child) = child.parse::<u32>() {
                        let shares = args.iter().any(|a| a.contains("CLONE_FS"));
                        self.start_in(child, self.cwd[&pid], shares);
                        for line in self.early.remove(&child).unwrap_or_default() {
                            self.line(&line);
                        }
                    }
                }
            }
            "mkdir" => self.make_dir(pid, None, args.first(), &ret),
            "mkdirat" => self.make_dir(pid, args.first(), args.get(1), &ret),
            "mknod" | "truncate" | "truncate64" | "chmod" | "chown" | "lchown" | "utime"
            | "utimes" | "setxattr" | "lsetxattr" | "removexattr" | "lremovexattr" => {
                self.change(pid, None, args.first(), &ret)
            }
            "mknodat" | "fchmodat" | "fchmodat2" | "fchownat" | "utimensat" | "futimesat" => {
                self.change(pid, args.first(), args.get(1), &ret)
            }
            "unlink" | "rmdir" => self.remove(pid, None, args.first(), &ret),
            "unlinkat" => self.remove(pid, args.first(), args.get(1), &ret),
            "rename" => {
                self.rename(pid, (None, args.first()), (None, args.get(1)), &args, &ret);
            }
            "renameat" | "renameat2" => self.rename(
                pid,
                (args.first(), args.get(1)),
                (args.get(2), args.get(3)),
                &args,
                &ret,
            ),
            "link" => {
                self.look(pid, None, args.first(), &ret, false);
                self.create(pid, None, args.get(1), &ret);
            }
            "linkat" => {
                self.look(pid, args.first(), args.get(1), &ret, false);
                self.create(pid, args.get(2), args.get(3), &ret);
            }
            "symlink" => self.symlink(pid, args.first(), None, args.get(1), &ret),
            "symlinkat" => self.symlink(pid, args.first(), args.get(1), args.get(2), &ret),
            "bind" => {
                if let (true, Some(addr)) = (ok, args.get(1)) {
                    if let Some(port) = port(addr) {
                        self.own_ports.insert(port);
                    } else if let Some(path) = quoted_after(addr, "sun_path=") {
                        self.own_sockets.insert(path.to_string());
                    }
                }
            }
            "getsockname" => {
                // The port the kernel picked for `bind(port 0)`.
                if let (true, Some(port)) = (ok, args.get(1).and_then(|a| port(a))) {
                    self.own_ports.insert(port);
                }
            }
            "connect" => {
                let reached = match ret {
                    Ret::Ok(_) | Ret::Unknown => true,
                    // A refused or missing server is still something outside
                    // that could answer next time; only a socket file that
                    // isn't there is plainly nothing.
                    Ret::Err(e) => !(e == "ENOENT" || e == "ENOTDIR"),
                };
                if let (true, Some(addr)) = (reached, args.get(1)) {
                    self.reach(addr);
                }
            }
            "sendto" => {
                if let Some(addr) = args.get(4) {
                    self.reach(addr);
                }
            }
            "sendmsg" | "sendmmsg" => {
                if let Some(at) = args
                    .get(1)
                    .and_then(|a| a.find("msg_name={").map(|i| &a[i..]))
                {
                    self.reach(at);
                }
            }
            "io_uring_setup" => {
                if ok {
                    self.problem("it uses io_uring, whose file reads can't be traced");
                }
            }
            "getcwd" | "statfs" | "statfs64" | "umask" => {}
            other => {
                if ok {
                    self.problem(format!("it calls {other}, which Yonk does not follow"));
                }
            }
        }
    }

    fn open(&mut self, pid: u32, name: &str, args: &[&str], ret: &Ret) {
        let (dir, path, flags) = match name {
            "open" => (None, args.first(), args.get(1).copied()),
            "creat" => (None, args.first(), Some("O_WRONLY|O_CREAT|O_TRUNC")),
            _ => (args.first(), args.get(1), args.get(2).copied()),
        };
        let flags = flags.unwrap_or("");
        let has = |f: &str| {
            flags
                .split(|c: char| !(c.is_ascii_uppercase() || c == '_'))
                .any(|x| x == f)
        };
        let writes = has("O_WRONLY") || has("O_RDWR") || has("O_TRUNC") || has("O_TMPFILE");
        if !writes {
            self.look(pid, dir, path, ret, false);
            // Where the path really led, which matters when a link that is
            // not an input itself (the command's own, or in a cache) was used.
            if let Ret::Ok(fd) = ret {
                match fd_path(fd.trim_start_matches(digit)) {
                    Some(real) => self.input(real, |_| {}),
                    None => self.problem("an unreadable file descriptor"),
                }
            }
            // `O_CREAT` without write access can still make the file.
            if has("O_CREAT") {
                self.change(pid, dir, path, ret);
            }
            return;
        }
        if has("O_TMPFILE") {
            return;
        }
        // Reading and writing: what it held matters, unless this call emptied
        // it or made it.
        if let (Ret::Ok(_), Some(p)) = (ret, path.and_then(|p| self.resolve(pid, dir, p))) {
            if has("O_CREAT") && has("O_EXCL") {
                self.was_missing(p);
            } else if !self.is_own(&p) {
                // The log doesn't say whether it was there.
                self.maybe_old.insert(p);
            }
        }
        if has("O_RDWR") && !has("O_CREAT") && !has("O_TRUNC") {
            self.look(pid, dir, path, ret, false);
        }
        self.change(pid, dir, path, ret);
    }

    /// The command looked at a path without changing it.
    fn look(
        &mut self,
        pid: u32,
        dir: Option<&&str>,
        path: Option<&&str>,
        ret: &Ret,
        executed: bool,
    ) {
        // `newfstatat(3</x>, "", ...)`: a file that is already open.
        if dir.is_some() && matches!(path, Some(&"\"\"")) {
            return;
        }
        let missing = matches!(ret, Ret::Err("ENOENT" | "ENOTDIR"));
        // A null path asks about the file descriptor.
        if matches!(path, Some(&"NULL")) {
            return;
        }
        let arg = path.copied().unwrap_or("");
        let Some(path) = self.resolve(pid, dir, arg) else {
            // A bad pointer reads nothing.
            if !matches!(ret, Ret::Err("EFAULT")) {
                self.problem("a path in the trace is unreadable");
            }
            return;
        };
        let ran = executed && matches!(ret, Ret::Ok(_) | Ret::Unknown);
        if ran {
            self.out.executed.insert(path.clone());
        } else if !missing && self.is_own(&path) && self.out.executed.contains(&path) {
            self.out.own_scripts.insert(path.clone());
        }
        if through_proc(&path) {
            self.problem("it reaches files through /proc");
        }
        // `link/../x`: which `x` that is depends on the link.
        if let Some(raw) = self.unresolved(pid, dir, arg) {
            self.input_as(raw, missing, |_| {});
        }
        self.input_as(path, missing, |a| a.executed |= ran);
    }

    fn input(&mut self, path: PathBuf, set: impl FnOnce(&mut Access)) {
        self.input_as(path, false, set);
    }

    fn input_as(&mut self, path: PathBuf, missing: bool, set: impl FnOnce(&mut Access)) {
        if self.is_own(&path) {
            return;
        }
        let first = !self.out.inputs.contains_key(&path);
        let access = self.out.inputs.entry(path).or_default();
        if first {
            access.missing = missing;
        }
        set(access);
    }

    /// Written by the command itself, or inside a directory it made.
    fn is_own(&self, path: &Path) -> bool {
        self.out.written.contains(path)
            || (!self.created_dirs.is_empty()
                && path.ancestors().any(|a| self.created_dirs.contains(a)))
    }

    fn change(&mut self, pid: u32, dir: Option<&&str>, path: Option<&&str>, ret: &Ret) {
        if let Ret::Err(_) = ret {
            return self.look(pid, dir, path, ret, false);
        }
        if matches!(path, Some(&"NULL" | &"\"\"")) {
            // `utimensat(3</x>, NULL, ...)` touches an open file.
            return;
        }
        match path.and_then(|p| self.resolve(pid, dir, p)) {
            Some(p) => self.write(p),
            None => self.problem("a path in the trace is unreadable"),
        }
    }

    /// The command wrote to a path. That worked because its directory exists.
    fn write(&mut self, path: PathBuf) {
        if let (false, Some(parent)) = (self.is_own(&path), path.parent()) {
            self.input(parent.to_path_buf(), |_| {});
        }
        self.out.written.insert(path);
    }

    /// A call that only works when nothing is there yet.
    fn was_missing(&mut self, path: PathBuf) {
        self.input_as(path, true, |_| {});
    }

    /// [`change`](Self::change) for calls that fail when the path exists.
    fn create(&mut self, pid: u32, dir: Option<&&str>, path: Option<&&str>, ret: &Ret) {
        if let (Ret::Ok(_), Some(p)) = (ret, path.and_then(|p| self.resolve(pid, dir, p))) {
            self.was_missing(p);
        }
        self.change(pid, dir, path, ret);
    }

    fn symlink(
        &mut self,
        pid: u32,
        to: Option<&&str>,
        dir: Option<&&str>,
        path: Option<&&str>,
        ret: &Ret,
    ) {
        self.create(pid, dir, path, ret);
        if let Ret::Ok(_) = ret {
            let link = path.and_then(|p| self.resolve(pid, dir, p));
            match (link, to.and_then(|t| unquote(t))) {
                (Some(link), Some(to)) => {
                    let to = tidy(&link.parent().unwrap_or(Path::new("/")).join(to));
                    self.links.push((link, to));
                }
                _ => self.problem("a path in the trace is unreadable"),
            }
        }
    }

    fn make_dir(&mut self, pid: u32, dir: Option<&&str>, path: Option<&&str>, ret: &Ret) {
        self.create(pid, dir, path, ret);
        if let (Ret::Ok(_), Some(p)) = (ret, path.and_then(|p| self.resolve(pid, dir, p))) {
            self.created_dirs.insert(p);
        }
    }

    fn remove(&mut self, pid: u32, dir: Option<&&str>, path: Option<&&str>, ret: &Ret) {
        if let Ret::Err(_) = ret {
            return self.look(pid, dir, path, ret, false);
        }
        match path.and_then(|p| self.resolve(pid, dir, p)) {
            Some(p) => {
                if !self.is_own(&p) {
                    self.out.removed.insert(p.clone());
                } else if self.maybe_old.remove(&p) {
                    // If it is there next time, the command must run: it
                    // would read or remove it.
                    let a = self.out.inputs.entry(p.clone()).or_default();
                    a.missing = true;
                }
                // Gone now: whatever comes back there is the command's own.
                self.write(p);
            }
            None => self.problem("a path in the trace is unreadable"),
        }
    }

    fn rename(
        &mut self,
        pid: u32,
        from: (Option<&&str>, Option<&&str>),
        to: (Option<&&str>, Option<&&str>),
        args: &[&str],
        ret: &Ret,
    ) {
        if let Ret::Err(_) = ret {
            self.look(pid, from.0, from.1, ret, false);
            return;
        }
        if args.last().is_some_and(|a| a.contains("RENAME_EXCHANGE")) {
            self.problem("it swaps two files");
            return;
        }
        self.remove(pid, from.0, from.1, ret);
        self.change(pid, to.0, to.1, ret);
        // A directory moved into place brings files along, all its own: the
        // ones it did not make are in `removed`, which stops the recording.
        if let Some(p) = to.1.and_then(|p| self.resolve(pid, to.0, p)) {
            self.created_dirs.insert(p);
        }
    }

    /// A socket address the command sent to or connected to.
    fn reach(&mut self, addr: &str) {
        if addr.contains("AF_INET") {
            let ip = quoted_after(addr, "inet_addr(")
                .or_else(|| quoted_after(addr, "inet_pton(AF_INET6, "))
                .unwrap_or("an unknown address");
            let port = port(addr);
            let own = ip.starts_with("127.") || ip == "::1" || ip == "::ffff:127.0.0.1";
            match port {
                Some(p) if own => {
                    self.loopback.insert(p);
                }
                _ => {
                    let port = port.map_or(String::new(), |p| format!(":{p}"));
                    self.out.network.insert(format!("{ip}{port}"));
                }
            }
        } else if addr.contains("AF_UNIX") {
            if let Some(path) = quoted_after(addr, "sun_path=") {
                if !self.own_sockets.contains(path) {
                    self.out.network.insert(format!("the socket {path}"));
                }
            }
        } else if !(addr.contains("AF_NETLINK") || addr.contains("AF_UNSPEC") || addr == "NULL") {
            self.out.network.insert("an unknown kind of address".into());
        }
    }

    /// A path argument as given, made absolute, when resolving its `..` parts
    /// went through a symbolic link.
    fn unresolved(&self, pid: u32, dir: Option<&&str>, arg: &str) -> Option<PathBuf> {
        let path = PathBuf::from(unquote(arg)?);
        if !path.components().any(|c| c == Component::ParentDir) {
            return None;
        }
        let base = match dir {
            Some(d) if !d.starts_with("AT_FDCWD") => fd_path(d.trim_start_matches(digit))?,
            _ => self.dirs[self.cwd[&pid]].clone(),
        };
        let raw = base.join(path);
        let mut plain = PathBuf::new();
        for c in raw.components() {
            if c == Component::ParentDir {
                plain.pop();
            } else {
                plain.push(c);
            }
        }
        (plain != tidy(&raw)).then_some(raw)
    }

    /// The absolute path of a path argument, against `dir` (an `fd</path>` or
    /// `AT_FDCWD</path>`) or the thread's working directory.
    fn resolve(&self, pid: u32, dir: Option<&&str>, arg: &str) -> Option<PathBuf> {
        let path = PathBuf::from(unquote(arg)?);
        if path.is_absolute() {
            return Some(tidy(&path));
        }
        let base = match dir {
            Some(d) if !d.starts_with("AT_FDCWD") => fd_path(d.trim_start_matches(digit))?,
            _ => self.dirs[self.cwd[&pid]].clone(),
        };
        Some(tidy(&base.join(path)))
    }

    fn finish(mut self) -> Trace {
        if !self.seen_any {
            self.problem("the trace is empty");
        }
        if !self.early.is_empty() {
            self.problem("it is unclear which process started another");
        }
        for (link, to) in std::mem::take(&mut self.links) {
            // What is read through it shows under the link's name, not the
            // file's.
            if !self.is_own(&to) {
                self.problem(format!(
                    "it makes a link to files that are not its own ({} to {})",
                    link.display(),
                    to.display()
                ));
            }
        }
        for port in &self.loopback {
            if !self.own_ports.contains(port) {
                self.out.network.insert(format!("127.0.0.1:{port}"));
            }
        }
        self.out
    }
}

/// `/proc/<pid>/cwd/x` and `/proc/<pid>/root/x` are other names of `x`.
fn through_proc(path: &Path) -> bool {
    let parts: Vec<_> = path.iter().skip(1).collect();
    parts.len() > 3
        && parts[0] == "proc"
        && parts.iter().take(5).any(|p| *p == "cwd" || *p == "root")
}

fn digit(c: char) -> bool {
    c.is_ascii_digit()
}

fn clip(s: &str) -> String {
    s.chars().take(120).collect()
}

/// Drop `.` parts. `..` is resolved on disk when it can be, because
/// `link/..` is not the link's parent.
fn tidy(path: &Path) -> PathBuf {
    if !path.components().any(|c| c == Component::ParentDir) {
        return path.components().collect();
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        if c == Component::ParentDir {
            out = std::fs::canonicalize(&out).unwrap_or(out);
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

fn split_pid(line: &str) -> Option<(u32, &str)> {
    let end = line.find(|c: char| !c.is_ascii_digit())?;
    let pid = line[..end].parse().ok()?;
    Some((pid, line[end..].trim_start()))
}

/// `name(a, b) = ret` into its parts, minding quotes, brackets and the
/// `3</path>` form of file descriptors.
fn split_call(text: &str) -> Option<(&str, Vec<&str>, Ret<'_>)> {
    let open = text.find('(')?;
    let name = &text[..open];
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut args = Vec::new();
    let (mut depth, mut start, mut i) = (0usize, open + 1, open + 1);
    let end = loop {
        match *bytes.get(i)? {
            b'"' => i = skip_until(bytes, i + 1, b'"')?,
            // Only a descriptor (`3<`, `AT_FDCWD<`) opens a path.
            b'<' if i > 0
                && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'D')
                && bytes.get(i + 1) != Some(&b'<') =>
            {
                i = skip_until(bytes, i + 1, b'>')?
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' if depth == 0 => break i,
            b')' | b']' | b'}' => depth = depth.checked_sub(1)?,
            b',' if depth == 0 => {
                args.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    };
    let last = text[start..end].trim();
    if !last.is_empty() {
        args.push(last);
    }
    let ret = text[end + 1..].trim_start().strip_prefix('=')?.trim();
    let ret = if ret.starts_with('?') {
        Ret::Unknown
    } else if let Some(err) = ret.strip_prefix("-1 ") {
        Ret::Err(err.split(' ').next().unwrap_or(""))
    } else {
        Ret::Ok(ret)
    };
    Some((name, args, ret))
}

/// The index of the first unescaped `close` from `i` on.
fn skip_until(bytes: &[u8], mut i: usize, close: u8) -> Option<usize> {
    loop {
        match *bytes.get(i)? {
            b'\\' => i += 2,
            b if b == close => return Some(i),
            _ => i += 1,
        }
    }
}

/// The path of `</dir>` (what follows a descriptor's number).
fn fd_path(arg: &str) -> Option<PathBuf> {
    let inner = arg.strip_prefix('<')?;
    let end = skip_until(inner.as_bytes(), 0, b'>')?;
    let path = PathBuf::from(unescape(&inner[..end])?);
    path.is_absolute().then(|| tidy(&path))
}

/// A whole `"..."` argument; `None` for a pointer or a cut-off string.
fn unquote(arg: &str) -> Option<OsString> {
    let inner = arg.strip_prefix('"')?;
    let end = skip_until(inner.as_bytes(), 0, b'"')?;
    if end + 1 != inner.len() {
        return None;
    }
    unescape(&inner[..end])
}

/// Undo strace's C-style escapes.
fn unescape(s: &str) -> Option<OsString> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        let c = *b.get(i)?;
        i += 1;
        out.push(match c {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'v' => 0x0b,
            b'f' => 0x0c,
            b'0'..=b'7' => {
                let mut v = u32::from(c - b'0');
                let mut digits = 1;
                while digits < 3 && matches!(b.get(i), Some(b'0'..=b'7')) {
                    v = v * 8 + u32::from(b[i] - b'0');
                    i += 1;
                    digits += 1;
                }
                u8::try_from(v).ok()?
            }
            b'x' => {
                let v = u8::from_str_radix(s.get(i..i + 2)?, 16).ok()?;
                i += 2;
                v
            }
            other => other,
        });
    }
    os_string(out)
}

#[cfg(unix)]
fn os_string(bytes: Vec<u8>) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    Some(OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn os_string(bytes: Vec<u8>) -> Option<OsString> {
    String::from_utf8(bytes).ok().map(OsString::from)
}

/// The port in `htons(80)`; `None` for port 0, which is no port yet.
fn port(addr: &str) -> Option<u16> {
    let at = addr.find("htons(")? + "htons(".len();
    let digits: String = addr[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok().filter(|p| *p != 0)
}

/// The text of the string right after `key`, still escaped. An abstract
/// socket's `@"name"` counts too.
fn quoted_after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let rest = &text[text.find(key)? + key.len()..];
    let rest = rest.trim_start_matches('@').strip_prefix('"')?;
    let end = skip_until(rest.as_bytes(), 0, b'"')?;
    Some(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(log: &str) -> Trace {
        parse(log.as_bytes(), Path::new("/w")).unwrap()
    }

    fn inputs(t: &Trace) -> Vec<&str> {
        t.inputs.keys().map(|p| p.to_str().unwrap()).collect()
    }

    #[test]
    fn reads_probes_and_listings_are_inputs() {
        let t = trace(concat!(
            "10  execve(\"/bin/sh\", [\"sh\", \"a, b)\"], 0x7ffe /* 20 vars */) = 0\n",
            "10  openat(AT_FDCWD</w>, \"a.txt\", O_RDONLY|O_CLOEXEC) = 3</w/a.txt>\n",
            "10  access(\"nope\", R_OK) = -1 ENOENT (No such file or directory)\n",
            "10  getdents64(3</w/dir>, 0x55 /* 3 entries */, 32768) = 80\n",
            "10  newfstatat(3</w/a.txt>, \"\", {st_mode=S_IFREG|0644, st_size=3, ...}, AT_EMPTY_PATH) = 0\n",
            "10  openat(4</w/dir>, \"./x\\303\\251\\\"y\", O_RDONLY) = 5</w/dir/x\\303\\251\\\"y>\n",
            "10  +++ exited with 0 +++\n",
        ));
        assert!(t.problems.is_empty(), "{:?}", t.problems);
        assert_eq!(
            inputs(&t),
            ["/bin/sh", "/w/a.txt", "/w/dir", "/w/dir/xé\"y", "/w/nope"]
        );
        assert!(t.inputs[Path::new("/bin/sh")].executed);
        assert!(t.inputs[Path::new("/w/dir")].listed);
        assert!(t.inputs[Path::new("/w/nope")].missing);
        assert!(!t.inputs[Path::new("/w/a.txt")].missing);
    }

    #[test]
    fn own_files_are_not_inputs_but_files_read_first_are() {
        let t = trace(concat!(
            "1  mkdir(\"out\", 0777) = 0\n",
            "1  openat(AT_FDCWD</w>, \"out/a\", O_RDONLY) = -1 ENOENT (No such file or directory)\n",
            "1  openat(AT_FDCWD</w>, \"b\", O_WRONLY|O_CREAT|O_TRUNC, 0666) = 3</w/b>\n",
            "1  openat(AT_FDCWD</w>, \"b\", O_RDONLY) = 3</w/b>\n",
            "1  openat(AT_FDCWD</w>, \"c\", O_RDONLY) = 3</w/c>\n",
            "1  openat(AT_FDCWD</w>, \"c\", O_WRONLY|O_TRUNC) = 3</w/c>\n",
            "1  openat(AT_FDCWD</w>, \"d\", O_RDWR) = 3</w/d>\n",
            "1  renameat2(AT_FDCWD</w>, \"b\", AT_FDCWD</w>, \"e\", 0) = 0\n",
            "1  unlink(\"old\") = 0\n",
            "1  openat(AT_FDCWD</w>, \"db\", O_RDWR|O_CREAT, 0644) = 3</w/db>\n",
            "1  unlink(\"db\") = 0\n",
        ));
        assert!(t.problems.is_empty(), "{:?}", t.problems);
        assert_eq!(
            inputs(&t),
            ["/w", "/w/b", "/w/c", "/w/d", "/w/db", "/w/out"]
        );
        assert!(t.inputs[Path::new("/w/out")].missing);
        assert!(t.inputs[Path::new("/w/db")].missing);
        assert!(t.written.contains(Path::new("/w/e")));
        assert_eq!(t.removed.iter().collect::<Vec<_>>(), [Path::new("/w/old")]);
    }

    #[test]
    fn relative_paths_follow_each_process() {
        let t = trace(concat!(
            "1  chdir(\"sub\") = 0\n",
            "1  vfork( <unfinished ...>\n",
            "2  chdir(\"deep\") = 0\n",
            "1  <... vfork resumed>) = 2\n",
            "2  access(\"x\", F_OK) = 0\n",
            "1  access(\"x\", F_OK <unfinished ...>\n",
            "2  fchdir(3</w/other>) = 0\n",
            "1  <... access resumed>) = 0\n",
            "2  readlink(\"y\", 0x7ffe, 10) = -1 EINVAL (Invalid argument)\n",
        ));
        assert!(t.problems.is_empty(), "{:?}", t.problems);
        let i = inputs(&t);
        // The child's first call came before its parent's vfork returned.
        assert!(i.contains(&"/w/sub/deep/x"), "{i:?}");
        assert!(i.contains(&"/w/sub/x"), "{i:?}");
        assert!(i.contains(&"/w/other/y"), "{i:?}");
    }

    #[test]
    fn the_network_shows_unless_it_is_the_commands_own_server() {
        let own = trace(concat!(
            "1  bind(3<s>, {sa_family=AF_INET, sin_port=htons(0), sin_addr=inet_addr(\"127.0.0.1\")}, 16) = 0\n",
            "1  getsockname(3<s>, {sa_family=AF_INET, sin_port=htons(4001), sin_addr=inet_addr(\"127.0.0.1\")}, [16]) = 0\n",
            "1  connect(4<s>, {sa_family=AF_INET, sin_port=htons(4001), sin_addr=inet_addr(\"127.0.0.1\")}, 16) = -1 EINPROGRESS (Operation now in progress)\n",
            "1  connect(5<s>, {sa_family=AF_UNIX, sun_path=\"/run/nscd/socket\"}, 110) = -1 ENOENT (No such file or directory)\n",
            "1  sendto(5<s>, [{nlmsg_len=20}], 20, 0, {sa_family=AF_NETLINK, nl_pid=0}, 12) = 20\n",
        ));
        assert!(own.network.is_empty(), "{:?}", own.network);
        for (line, want) in [
            ("1  connect(4<s>, {sa_family=AF_INET, sin_port=htons(5432), sin_addr=inet_addr(\"127.0.0.1\")}, 16) = 0\n", "127.0.0.1:5432"),
            ("1  connect(4<s>, {sa_family=AF_INET, sin_port=htons(443), sin_addr=inet_addr(\"10.1.2.3\")}, 16) = -1 ECONNREFUSED (Connection refused)\n", "10.1.2.3:443"),
            ("1  connect(4<s>, {sa_family=AF_INET6, sin6_port=htons(443), sin6_flowinfo=htonl(0), inet_pton(AF_INET6, \"2606:4700::1\", &sin6_addr), sin6_scope_id=0}, 28) = 0\n", "2606:4700::1:443"),
            ("1  connect(4<s>, {sa_family=AF_UNIX, sun_path=\"/var/run/docker.sock\"}, 23) = 0\n", "the socket /var/run/docker.sock"),
            ("1  sendto(4<s>, \"x\", 1, 0, {sa_family=AF_INET, sin_port=htons(53), sin_addr=inet_addr(\"8.8.8.8\")}, 16) = 1\n", "8.8.8.8:53"),
        ] {
            let t = trace(line);
            assert!(t.network.contains(want), "{line}: {:?}", t.network);
        }
    }

    #[test]
    fn what_it_cannot_follow_is_a_problem() {
        for line in [
            "",
            "garbage\n",
            "1  open(\n",
            "1  mount(\"a\", \"/b\", \"ext4\", 0, NULL) = 0\n",
            "1  io_uring_setup(64, {flags=0}) = 5\n",
            "1  openat(AT_FDCWD</w>, 0x7ffe1234, O_RDONLY) = 3</w/x>\n",
            "1  <... openat resumed>) = 3\n",
            "1  access(\"a\", F_OK) = 0\n2  access(\"x\", F_OK) = 0\n",
            "1  symlink(\"src\", \"l\") = 0\n",
            "1  stat(\"/proc/self/cwd/f\", {}) = 0\n",
            "1  clone(child_stack=NULL, flags=CLONE_UNTRACED|SIGCHLD) = 7\n",
        ] {
            assert!(!trace(line).problems.is_empty(), "{line:?}");
        }
        let denied =
            trace("1  io_uring_setup(64, {flags=0}) = -1 EPERM (Operation not permitted)\n");
        assert!(denied.problems.is_empty());
    }
}
