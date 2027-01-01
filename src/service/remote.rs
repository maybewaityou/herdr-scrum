//! The remote that a branch is pushed to, as the settings of Git name it, and the Git commands that
//! talk to it: they ask nothing in the terminal, end within a limit and show no password.

use std::collections::HashSet;
use std::env;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::bail;
use rustix::process::Signal;

use super::bundle::{git, is_commit_id, line_of};
use super::finalize::rev_parse;
use super::shell::output_file;
use crate::domain::test_setting;
use crate::process::Running;
use crate::process_list::{self, signal, with_descendants};

/// How long a remote gets to say where a branch is.
const ANSWER: Duration = Duration::from_secs(60);
/// How long commits may take on their way. The `pre-push` hook of the user runs within it too, and
/// some run all tests.
const TRANSFER: Duration = Duration::from_secs(30 * 60);
/// The integration tests have both limits this short.
const LIMIT_MS: &str = "HERDR_SCRUM_TEST_REMOTE_LIMIT_MS";
/// How long Git gets to remove its lock files before it is killed.
const TIDY_UP: Duration = Duration::from_secs(2);
/// How often what Git and the hook have written is passed on.
const LIVE_INTERVAL: Duration = Duration::from_millis(50);

const HEADS: &str = "refs/heads/";
/// Where Git keeps what it knows of the branches of its remotes. Nobody else writes there.
const REMOTES: &str = "refs/remotes/";

/// What the settings of Git call the remote that `branch` is pushed to, and the full name of the
/// branch there. `None` if nothing is set.
fn push_settings(repo: &Path, branch: &str) -> anyhow::Result<Option<(String, String)>> {
    let format = "--format=%(push:remotename)%0a%(push:remoteref)%0a\
                  %(upstream:remotename)%0a%(upstream:remoteref)";
    let settings = git(repo, &["for-each-ref", format, &format!("{HEADS}{branch}")])?;
    let settings = String::from_utf8_lossy(&settings);
    let mut settings = settings.lines().map(str::to_string);
    let mut next = || settings.next().unwrap_or_default();
    let (name, by_refspec, upstream, upstream_branch) = (next(), next(), next(), next());
    // With a dot, the upstream is another branch of this repository.
    if name.is_empty() || name == "." {
        return Ok(None);
    }
    let target = if !by_refspec.is_empty() {
        by_refspec
    } else if upstream == name && !upstream_branch.is_empty() {
        upstream_branch
    } else {
        format!("{HEADS}{branch}")
    };
    Ok(Some((name, target)))
}

/// Where a remote fetches from and pushes to, as the settings of Git name them.
struct Addresses {
    /// The address a fetch uses.
    fetched: Vec<String>,
    /// Every address a fetch uses, as the settings name them.
    all: Vec<String>,
    /// Every address a push goes to, as the settings name them. Empty if there is no `pushurl`.
    pushed: Vec<String>,
}

impl Addresses {
    fn of(repo: &Path, name: &str) -> Self {
        let lines = |args: &[&str]| -> Vec<String> {
            let output = git(repo, args).unwrap_or_default();
            let output = String::from_utf8_lossy(&output);
            output.lines().map(str::to_string).collect()
        };
        Self {
            fetched: lines(&["ls-remote", "--get-url", "--", name]),
            all: lines(&["remote", "get-url", "--all", "--", name]),
            pushed: lines(&["remote", "get-url", "--push", "--all", "--", name]),
        }
    }

    /// Whether a push goes to other addresses than a fetch from the remote does.
    fn elsewhere(&self) -> bool {
        !self.pushed.is_empty() && self.pushed != self.all
    }

    /// The push addresses as they may be shown.
    fn shown_pushed(&self) -> Vec<String> {
        self.pushed.iter().map(|it| without_user_info(it)).collect()
    }
}

/// Where herdr-scrum keeps where a branch is at the first push address when that is not the
/// address that Git fetches from. Only a hash of the address is part of it, as
/// [`address_for_command`] names it: without a password, and without the user name of addresses
/// other than `ssh`, so that another push address or another `ssh` user is not told by what was
/// learned of the old one.
fn pushed_place(name: &str, branch: &str, address: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in address.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("refs/scrum/pushed/{name}/{hash:016x}/{branch}")
}

/// The object that `reference` points at, of whatever type, if it is there.
fn object_at(repo: &Path, reference: &str) -> Option<String> {
    let output = git(repo, &["rev-parse", "--verify", "--quiet", reference]).ok()?;
    let object = String::from_utf8_lossy(&output).trim().to_string();
    (!object.is_empty()).then_some(object)
}

/// The tree of the commit that is checked out. It is no commit, so it can say that a branch is
/// not there without being taken for where it is.
fn tree_of_head(repo: &Path) -> Option<String> {
    object_at(repo, "HEAD^{tree}")
}

/// The branch here in which Git keeps where the one that `branch` is pushed to was when it last
/// heard of it, such as `refs/remotes/origin/main`. That one need not be there yet. `None` if
/// nothing says where to push, if Git keeps nothing for that remote, such as one that is only an
/// address, or if pushes go to another address than fetches and nothing is known of that address
/// yet. No remote is asked for this.
pub(super) fn tracking_branch(repo: &Path, branch: &str) -> anyhow::Result<Option<String>> {
    let Some((name, target)) = push_settings(repo, branch)? else {
        return Ok(None);
    };
    let addresses = Addresses::of(repo, &name);
    if addresses.elsewhere() {
        let Some(remote_branch) = target.strip_prefix(HEADS) else {
            return Ok(None);
        };
        let Some(address) = addresses.pushed.first() else {
            return Ok(None);
        };
        let place = pushed_place(&name, remote_branch, &address_for_command(address));
        // The ref may point at a tree, which says that the branch was found not to be there.
        return Ok(object_at(repo, &place).is_some().then_some(place));
    }
    Ok(kept_in(repo, &name, &target).map(|kept| kept.place))
}

/// Where a fetch puts a branch of a remote.
struct Kept {
    place: String,
    /// The settings have a `+` there: it also moves if that takes commits away from it.
    is_forced: bool,
}

/// Where a fetch from the remote `name` puts its branch `target`.
fn kept_in(repo: &Path, name: &str, target: &str) -> Option<Kept> {
    // Git fails if there is no such setting.
    let refspecs = git(
        repo,
        &["config", "--get-all", &format!("remote.{name}.fetch")],
    )
    .ok()?;
    let refspecs = String::from_utf8_lossy(&refspecs);
    let places = refspecs.lines().filter_map(|refspec| {
        let forced = refspec.strip_prefix('+');
        let (from, to) = forced.unwrap_or(refspec).split_once(':')?;
        let place = match from.split_once('*') {
            Some((before, after)) => {
                let middle = target.strip_prefix(before)?.strip_suffix(after)?;
                to.replacen('*', middle, 1)
            }
            None => (from == target).then(|| to.to_string())?,
        };
        let is_forced = forced.is_some();
        // In a mirror it is the branch here itself, which says nothing about the remote.
        let is_kept = place.starts_with("refs/") && !place.starts_with(HEADS);
        is_kept.then_some(Kept { place, is_forced })
    });
    let places: Vec<Kept> = places.collect();
    let is_usual = |kept: &Kept| kept.place.starts_with(REMOTES);
    let usual = places.iter().position(is_usual);
    places.into_iter().nth(usual.unwrap_or(0))
}

/// Why a command that talks to a remote did not do what it should.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// What Git has written, word for word except for what [`Secrets`] hides. If somebody has got
    /// that already, only how it has ended.
    Git(String),
    /// Git refused a push. [`needs_password`](Self::Refused::needs_password) is true only when Git
    /// could not log in, as far as asking it again shows.
    Refused { how: String, needs_password: bool },
    /// It was ended after this long.
    TimeIsUp(Duration),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Git(format!("git could not be run: {error}"))
    }
}

/// How a push ended without arriving.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ended {
    /// Git could not be run.
    Git(String),
    /// Git or a hook refused it. `code` is how Git ended.
    Refused {
        how: String,
        code: Option<i32>,
    },
    TimeIsUp(Duration),
}

impl From<io::Error> for Ended {
    fn from(error: io::Error) -> Self {
        Self::Git(format!("git could not be run: {error}"))
    }
}

/// Where a branch is pushed to.
#[derive(Clone)]
pub(super) struct Remote {
    repo: PathBuf,
    /// What the settings call it. This can also be an address, with a password in it.
    name: String,
    /// The branch there, without `refs/heads/`.
    branch: String,
    /// Those that a push goes to, as they may be shown.
    addresses: Vec<String>,
    /// Where the branch is asked, when the settings push to other addresses than they fetch from.
    /// This is the first push address, which Git pushes to along with the others. It can have a
    /// user and a password in it.
    ask_at: Option<String>,
    secrets: Secrets,
    /// The user has said how Git is to run `ssh`.
    has_own_ssh: bool,
    /// What is started has no terminal, see [`Self::without_terminal`].
    is_apart: bool,
}

/// Without the name, which may be an address.
impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Remote({} on {})", self.branch, self.name())
    }
}

impl Remote {
    /// Where the settings of Git have `branch` pushed to: its `pushRemote`, `remote.pushDefault` or
    /// the remote of its upstream. There it is the upstream if that is on the same remote, and the
    /// branch of the same name otherwise. `None` if nothing is set.
    pub fn of(repo: &Path, branch: &str) -> anyhow::Result<Option<Self>> {
        let Some((name, target)) = push_settings(repo, branch)? else {
            return Ok(None);
        };

        // Git only knows a remote by this command if it has a name.
        let addresses = Addresses::of(repo, &name);
        let push_elsewhere = addresses.elsewhere();
        let pushed_to = match addresses.pushed.is_empty() {
            true => &addresses.fetched,
            false => &addresses.pushed,
        };
        let shown = match addresses.pushed.is_empty() {
            true => addresses
                .fetched
                .iter()
                .map(|address| without_user_info(address))
                .collect(),
            false => addresses.shown_pushed(),
        };
        let all = [&name]
            .into_iter()
            .chain(&addresses.fetched)
            .chain(&addresses.all)
            .chain(pushed_to);
        let secrets = Secrets::of(all);
        let Some(target) = target.strip_prefix(HEADS) else {
            bail!(
                "the settings of Git push {branch} to {target} on {}, which is not a branch, so \
                 nothing was pushed; push it yourself",
                without_user_info(&name)
            );
        };
        Ok(Some(Self {
            repo: repo.to_path_buf(),
            branch: target.to_string(),
            addresses: shown,
            ask_at: push_elsewhere.then(|| pushed_to[0].clone()),
            secrets,
            has_own_ssh: git(repo, &["config", "--get", "core.sshCommand"])
                .is_ok_and(|output| !output.is_empty()),
            is_apart: false,
            name,
        }))
    }

    /// Have all that is started for this remote run without a terminal: nobody can answer what Git,
    /// `ssh` or a hook asks there while the board is on the screen, and it would take the keys of
    /// the board. It ends with this process, like every [helper](crate::process::Running::helper).
    pub fn without_terminal(mut self) -> Self {
        self.is_apart = true;
        self
    }

    /// Its name, or its address without the user.
    pub fn name(&self) -> String {
        without_user_info(&self.name)
    }

    /// Where the branch is asked: the remote itself, or its first push address when the settings
    /// push to others than they fetch from. This can have a user and a password in it.
    fn asks(&self) -> &str {
        self.ask_at.as_deref().unwrap_or(&self.name)
    }

    /// Where the branch is asked, as a command can be run: without a password, and with the user
    /// name that an `ssh` address needs. Other addresses are shown without their user and password.
    pub fn command_address(&self) -> String {
        address_for_command(self.asks())
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    pub fn addresses(&self) -> &[String] {
        &self.addresses
    }

    /// The commit that the branch is at there. `None` if the remote has no such branch.
    pub fn commit(&self) -> Result<Option<String>, Failure> {
        let full_name = format!("{HEADS}{}", self.branch);
        let args = ["ls-remote", "--refs", "--", self.asks(), &full_name];
        let limit = test_setting(LIMIT_MS, ANSWER);
        let answer = self.ask(self.command(&args), limit)?;
        // Git also lists a branch whose name only ends like this.
        let mut listed = answer.lines().filter_map(|line| line.split_once('\t'));
        let found = listed.find(|(_, name)| *name == full_name);
        Ok(found.map(|(commit, _)| commit.to_string()))
    }

    /// Have Git keep that the branch there is at `commit`, which is here, as a fetch does. With
    /// `None`, a question has found that the branch is not there: the ref then points at a tree,
    /// which no commit can be taken for, and everything merged so far counts as unpushed.
    ///
    /// When pushes go to another address than fetches, that is kept under `refs/scrum/pushed/`,
    /// see [`pushed_place`].
    ///
    /// This is done for a human who only looks, so nothing but what Git knows of its remotes ever
    /// moves. The settings can also name a tag or anything else of the user. A fetch takes care of
    /// those, and of commits that only a `+` may take away, but `update-ref` does not.
    pub fn note(&self, commit: Option<&str>) -> anyhow::Result<()> {
        let target = format!("{HEADS}{}", self.branch);
        let kept = match &self.ask_at {
            Some(address) => Some(Kept {
                place: pushed_place(&self.name, &self.branch, &address_for_command(address)),
                is_forced: true,
            }),
            None => kept_in(&self.repo, &self.name, &target)
                .filter(|kept| kept.place.starts_with(REMOTES)),
        };
        let Some(kept) = kept else {
            return Ok(());
        };
        if commit.is_none() && !kept.is_forced {
            return Ok(());
        }
        // The ref can point at a tree, which says that the branch was not there: it is the old
        // value of a ref that is to be a commit again, but no commit to compare with.
        let before = match kept.is_forced {
            true => object_at(&self.repo, &kept.place),
            false => rev_parse(&self.repo, &kept.place),
        };
        if let Some(commit) = commit
            && let Some(before) = &before
            && !kept.is_forced
        {
            let lost = format!("{commit}..{before}");
            let lost = git(&self.repo, &["rev-list", "--max-count=1", &lost])?;
            if !lost.is_empty() {
                return Ok(());
            }
        }
        let at = match commit {
            Some(commit) => commit.to_string(),
            None => match tree_of_head(&self.repo) {
                Some(tree) => tree,
                None => return Ok(()),
            },
        };
        // Without an object before, there must be none. It can be another name for a branch here.
        let before = before.unwrap_or_default();
        let note = ["update-ref", "--no-deref", "-m", "push: asked"];
        let args = [
            &note[..],
            &[kept.place.as_str(), at.as_str(), before.as_str()],
        ]
        .concat();
        git(&self.repo, &args)?;
        Ok(())
    }

    /// Get the commits of the branch there. No branch or tag moves here, whatever the settings say
    /// about a fetch.
    pub fn fetch(&self) -> Result<(), Failure> {
        let full_name = format!("{HEADS}{}", self.branch);
        let args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--refmap=",
            "--no-recurse-submodules",
            "--",
            self.asks(),
            &full_name,
        ];
        let limit = test_setting(LIMIT_MS, TRANSFER);
        self.ask(self.command(&args), limit).map(|_| ())
    }

    /// Have the branch there go forward to `commit`, and have `live` get what Git and the
    /// `pre-push` hook write.
    ///
    /// There is no `+` and no option that could force it: the remote refuses whatever would take
    /// away a commit there.
    pub fn push(&self, commit: &str, live: &mut dyn FnMut(&str)) -> Result<(), Failure> {
        // Without a commit before the colon, Git would delete the branch.
        if !is_commit_id(commit) {
            let problem = format!("{commit:?} is not the full id of a commit");
            return Err(Failure::Git(problem));
        }
        let refspec = format!("{commit}:{HEADS}{}", self.branch);
        let limit = test_setting(LIMIT_MS, TRANSFER);
        let ended = self.tell(self.push_command(&refspec, false), limit, live);
        match ended {
            Ok(()) => Ok(()),
            Err(Ended::Git(how)) => Err(Failure::Git(how)),
            Err(Ended::TimeIsUp(limit)) => Err(Failure::TimeIsUp(limit)),
            Err(Ended::Refused { how, code }) => {
                // Git ends with 128 when it cannot talk to the remote, which it also does when it
                // cannot log in. Only then is it asked again whether that is why.
                let needs_password = code == Some(128) && self.cannot_log_in(&refspec);
                Err(Failure::Refused {
                    how,
                    needs_password,
                })
            }
        }
    }

    /// The push of `refspec` to this remote. With `dry_run`, nothing arrives and no hook of the
    /// user runs.
    fn push_command(&self, refspec: &str, dry_run: bool) -> Command {
        // Whatever the settings say, nothing else goes along: no tags, and no commits of a
        // submodule. If those are missing on their remote, Git says so and pushes nothing.
        let mut args = vec!["push", "--no-follow-tags", "--recurse-submodules=check"];
        if dry_run {
            args.extend(["--dry-run", "--no-verify"]);
        }
        args.extend(["--", &self.name, refspec]);
        self.command(&args)
    }

    /// Whether Git could not log in when it pushed `refspec`. It is asked again without hooks and
    /// without pushing anything, in English, because Git may say it in the language of the user.
    /// The hook of the push itself keeps the environment that the user has: this one does not run.
    fn cannot_log_in(&self, refspec: &str) -> bool {
        let mut probe = self.clone();
        probe.is_apart = true;
        let mut command = probe.push_command(refspec, true);
        command.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0");
        let limit = test_setting(LIMIT_MS, ANSWER);
        let (Ok((answer, _)), Ok((errors, mut said))) = (output_file(), output_file()) else {
            return false;
        };
        command.stdout(answer).stderr(errors);
        let Ok(Some(status)) = probe.run(command, limit, || {}) else {
            return false;
        };
        if status.success() {
            return false;
        }
        let mut bytes = Vec::new();
        if said.read_to_end(&mut bytes).is_err() {
            return false;
        }
        says_cannot_log_in(&String::from_utf8_lossy(&bytes))
    }

    /// Git in the repository. It does not ask for a password in the terminal, and neither does
    /// `ssh`, unless the user has set that themselves.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command.arg("-C").arg(&self.repo).args(args);
        let is_set = |name: &str| env::var_os(name).is_some();
        if self.is_apart || !is_set("GIT_TERMINAL_PROMPT") {
            command.env("GIT_TERMINAL_PROMPT", "0");
        }
        if !self.has_own_ssh && !is_set("GIT_SSH_COMMAND") && !is_set("GIT_SSH") {
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        command
    }

    /// What `command` prints. What it writes to the standard error is only told if it fails.
    fn ask(&self, mut command: Command, limit: Duration) -> Result<String, Failure> {
        let (answer, mut answered) = output_file()?;
        let (errors, mut said) = output_file()?;
        command.stdout(answer).stderr(errors);
        let status = self.run(command, limit, || {})?;
        let status = status.ok_or(Failure::TimeIsUp(limit))?;
        let read = |file: &mut File| -> io::Result<String> {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        if status.success() {
            return Ok(read(&mut answered)?);
        }
        let said = self.secrets.hide(read(&mut said)?.trim_end());
        Err(Failure::Git(match said.is_empty() {
            true => ended_with(status),
            false => said,
        }))
    }

    /// Run `command`, and have `live` get all that it writes, as it writes it.
    fn tell(
        &self,
        mut command: Command,
        limit: Duration,
        live: &mut dyn FnMut(&str),
    ) -> Result<(), Ended> {
        let (output, file) = output_file()?;
        command.stdout(output.try_clone()?).stderr(output);
        let mut written = Written {
            file,
            read: 0,
            held_back: Vec::new(),
            secrets: &self.secrets,
            live,
        };
        let status = self.run(command, limit, || written.pass_on(false))?;
        written.pass_on(true);
        match status.ok_or(Ended::TimeIsUp(limit))? {
            status if status.success() => Ok(()),
            status => Err(Ended::Refused {
                how: ended_with(status),
                code: status.code(),
            }),
        }
    }

    /// Run `command` without any input. Unless this is [`Self::without_terminal`], it has the
    /// terminal of this process: a hook can ask the user there, and Ctrl-C ends all of it. `None`
    /// if it did not end within `limit`; then it is ended with all that it has started. Its output
    /// has to go to files, because a pipe could be held open for longer.
    fn run(
        &self,
        mut command: Command,
        limit: Duration,
        mut now_and_then: impl FnMut(),
    ) -> io::Result<Option<ExitStatus>> {
        let command = command.stdin(Stdio::null());
        let mut running = match self.is_apart {
            true => Running::helper(command)?,
            false => Running::spawn(command)?,
        };
        let started = Instant::now();
        while let Some(left) = limit.checked_sub(started.elapsed()) {
            let status = running.wait_for(left.min(LIVE_INTERVAL))?;
            now_and_then();
            if status.is_some() {
                return Ok(status);
            }
        }
        end(&mut running);
        Ok(None)
    }
}

fn ended_with(status: ExitStatus) -> String {
    format!("git ended with {status}")
}

/// Whether what Git wrote, in English, says that it could not log in. What it says otherwise is
/// not taken as one: nothing is advised then.
fn says_cannot_log_in(said: &str) -> bool {
    let said = said.to_ascii_lowercase();
    const SAYS: [&str; 9] = [
        "could not read username",
        "could not read password",
        "authentication failed",
        "permission denied (",
        "permission denied, please try again",
        "no more authentication methods to try",
        "too many authentication failures",
        "http basic: access denied",
        "the requested url returned error: 401",
    ];
    SAYS.iter().any(|says| said.contains(says))
}

/// End Git with what it has started, such as `ssh` or a hook. They can be in the same process group
/// as this process, so that cannot be told to end.
fn end(running: &mut Running) {
    let all = process_list::list();
    let tree = with_descendants(HashSet::from([running.id()]), &all);
    let tree = all.iter().filter(|process| tree.contains(&process.pid()));
    let tree: Vec<_> = tree.map(|process| process.id).collect();
    let send = |kind| {
        for id in &tree {
            signal(*id, kind);
        }
    };
    send(Signal::TERM);
    // One that was stopped only hears of it once it goes on.
    send(Signal::CONT);
    let _ = running.wait_for(TIDY_UP);
    send(Signal::KILL);
    running.kill();
}

/// What a running command has written to a file, on its way to whoever watches.
struct Written<'a> {
    file: File,
    /// How much of the file has been read.
    read: u64,
    /// The beginning of a line whose end is not there yet.
    held_back: Vec<u8>,
    secrets: &'a Secrets,
    live: &'a mut dyn FnMut(&str),
}

impl Written<'_> {
    /// Pass on whole lines, so that no password is torn apart and missed. If nothing has come since
    /// the last time, the command may have asked something and wait.
    fn pass_on(&mut self, is_over: bool) {
        // Only what is there now: a command can write faster than this reads.
        let size = self.file.metadata().map_or(self.read, |it| it.len());
        let before = self.held_back.len();
        let mut new = Read::by_ref(&mut self.file).take(size - self.read);
        // Nobody misses more than this text if it cannot be read.
        let _ = new.read_to_end(&mut self.held_back);
        self.read = size;
        let is_quiet = self.held_back.len() == before;
        let ends = |byte: &u8| matches!(byte, b'\n' | b'\r');
        let end = if is_quiet || is_over {
            self.held_back.len()
        } else {
            let last = self.held_back.iter().rposition(ends);
            last.map_or(0, |last| last + 1)
        };
        let lines: Vec<u8> = self.held_back.drain(..end).collect();
        if !lines.is_empty() {
            (self.live)(&self.secrets.hide(&String::from_utf8_lossy(&lines)));
        }
    }
}

/// The user names and passwords in the addresses of a remote, which nobody gets to see.
#[derive(Clone, Default)]
struct Secrets {
    /// `user:password` and the like, as it is in an address.
    user_infos: Vec<String>,
    /// As in the address, and as Git or a server may repeat them. The long ones come first.
    passwords: Vec<String>,
    users: Vec<String>,
}

impl Secrets {
    fn of<'a>(addresses: impl IntoIterator<Item = &'a String>) -> Self {
        let mut secrets = Self::default();
        for address in addresses {
            let Some((start, end)) = user_info(address) else {
                continue;
            };
            let user_info = &address[start..end];
            secrets.user_infos.push(user_info.to_string());
            let (user, password) = user_info.split_once(':').unwrap_or((user_info, ""));
            // That is how everybody logs in to a server for Git, and Git uses the word a lot.
            if user != "git" {
                secrets.users.extend([user.to_string(), decoded(user)]);
            }
            let password = [password.to_string(), decoded(password)];
            secrets.passwords.extend(password);
        }
        for texts in [&mut secrets.passwords, &mut secrets.users] {
            texts.retain(|text| !text.is_empty());
            texts.sort_by_key(|text| std::cmp::Reverse(text.len()));
            texts.dedup();
        }
        secrets
    }

    /// `text` without them. A name only counts as a word of its own, and so does a password that is
    /// too short to be one.
    fn hide(&self, text: &str) -> String {
        let mut text = without_user_info(text);
        for user_info in &self.user_infos {
            text = text.replace(&format!("{user_info}@"), "");
        }
        for password in &self.passwords {
            text = if password.len() < 4 {
                without_word(&text, password)
            } else {
                text.replace(password, HIDDEN)
            };
        }
        for user in &self.users {
            text = without_word(&text, user);
        }
        text
    }
}

const HIDDEN: &str = "***";

/// Replace `word` wherever it is not only a part of a longer one.
fn without_word(text: &str, word: &str) -> String {
    let goes_on = |char: char| char.is_alphanumeric() || char == '_';
    let mut clean = String::new();
    let mut done = 0;
    for (at, _) in text.match_indices(word) {
        let end = at + word.len();
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(goes_on) && !after.is_some_and(goes_on) {
            clean.push_str(&text[done..at]);
            clean.push_str(HIDDEN);
            done = end;
        }
    }
    clean + &text[done..]
}

/// An address as a command can run it: an `ssh` user name stays, because the remote needs it and
/// it is no secret, while a password and the user information of other addresses stay hidden.
fn address_for_command(address: &str) -> String {
    let is_ssh = match address.split_once("://") {
        Some((scheme, _)) => matches!(scheme, "ssh" | "git+ssh" | "ssh+git"),
        // `user@host:path` is how Git names an `ssh` address.
        None => user_info(address).is_some(),
    };
    if !is_ssh {
        return without_user_info(address);
    }
    let Some((start, at)) = user_info(address) else {
        return address.to_string();
    };
    let user_info = &address[start..at];
    match user_info.split_once(':') {
        // Without a password there is nothing to hide.
        None => address.to_string(),
        Some((user, _)) => {
            let mut clean = String::with_capacity(address.len());
            clean.push_str(&address[..start]);
            clean.push_str(user);
            clean.push_str(&address[at..]);
            clean
        }
    }
}

/// `text` with every address in it as it is without a user and a password.
fn without_user_info(text: &str) -> String {
    let mut clean = String::new();
    let mut rest = text;
    while let Some(scheme) = rest.find("://") {
        let (before, after) = rest.split_at(scheme + 3);
        clean.push_str(before);
        let end = after.find(|char: char| char.is_whitespace() || "'\"<>".contains(char));
        let address = &after[..end.unwrap_or(after.len())];
        // The `@` goes as well.
        rest = &after[user_info_in(address).map_or(0, |length| length + 1)..];
    }
    clean.push_str(rest);
    match user_info(&clean) {
        // `user@host:path`, which is only looked for where the whole text is an address.
        Some((start, end)) if !clean.contains(char::is_whitespace) => {
            clean.replace_range(start..=end, "");
            clean
        }
        _ => clean,
    }
}

/// Where the user and the password are in an address: their start, and the `@` after them.
fn user_info(address: &str) -> Option<(usize, usize)> {
    if let Some(scheme) = address.find("://") {
        let start = scheme + 3;
        return Some((start, start + user_info_in(&address[start..])?));
    }
    // `user@host:path`, or `[user@host:port]:path`. A path has a slash before its first colon.
    let (host, _) = address.split_once(':')?;
    let start = usize::from(host.starts_with('['));
    let end = host.rfind('@').filter(|_| !host.contains('/'))?;
    Some((start, end))
}

/// The length of `user:password` at the start of an address whose scheme was cut off.
fn user_info_in(address: &str) -> Option<usize> {
    let host = address.split(['/', '?', '#']).next()?;
    host.rfind('@').or_else(|| {
        // Somebody has forgotten to write `%2F` for a slash in the password: Git cannot make
        // anything of the address, and repeats it.
        let (_, port) = host.split_once(':')?;
        let is_port = port.bytes().all(|byte| byte.is_ascii_digit());
        address.rfind('@').filter(|_| !is_port)
    })
}

/// `text` with `%40` as `@` and so on.
fn decoded(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((first, others)) = rest.split_first() {
        let code = others.get(..2).filter(|_| *first == b'%');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &others[2..];
            }
            None => {
                bytes.push(*first);
                rest = others;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whoever pushes from here, as the settings of Git name them.
pub(super) fn own_name(repo: &Path) -> Option<String> {
    let identity = line_of(&git(repo, &["var", "GIT_COMMITTER_IDENT"]).ok()?);
    let (name, _) = identity.split_once(" <")?;
    Some(name.to_string()).filter(|name| !name.is_empty())
}

#[cfg(test)]
impl Remote {
    /// `main` of `origin`, for a plan that nobody carries out.
    pub fn sample(address: &str) -> Self {
        Self {
            repo: "/nonexistent".into(),
            name: "origin".to_string(),
            branch: "main".to_string(),
            addresses: vec![address.to_string()],
            ask_at: None,
            secrets: Secrets::default(),
            has_own_ssh: false,
            is_apart: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::process::{assert_gone, pid_in, with_enough_time};
    use crate::service::bundle::tests::{commit, git, identify, path};
    use crate::test_fake::write_fake;
    use crate::test_script::for_at_most;

    /// A repository with one commit on `main`, which has a remote `origin` next to it.
    fn repository() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        git(dir.path(), &["init", "-q", "-b", "main", path(&repo)]);
        identify(&repo);
        commit(&repo, "first");
        git(dir.path(), &["init", "-q", "--bare", "origin.git"]);
        let origin = dir.path().join("origin.git");
        git(&repo, &["remote", "add", "origin", path(&origin)]);
        (dir, repo)
    }

    fn secrets(addresses: &[&str]) -> Secrets {
        let addresses: Vec<String> = addresses.iter().map(|it| it.to_string()).collect();
        Secrets::of(&addresses)
    }

    #[test]
    fn an_address_is_shown_without_a_user_and_a_password() {
        for (address, shown) in [
            ("https://alice:s3cret@host/a/b.git", "https://host/a/b.git"),
            ("https://ghp_token@host/a/b.git", "https://host/a/b.git"),
            ("https://alice:p@ss@host:8443/a", "https://host:8443/a"),
            ("https://alice:pa/ss@host/a", "https://host/a"),
            ("https://alice:pa#ss@host/a", "https://host/a"),
            ("ssh://git@host:22/a/b.git", "ssh://host:22/a/b.git"),
            ("git@host:a/b.git", "host:a/b.git"),
            ("[deploy@host:2222]:a/b.git", "[host:2222]:a/b.git"),
            // These have none.
            (
                "https://host:8443/@scope/b.git",
                "https://host:8443/@scope/b.git",
            ),
            ("https://host/a@b:c", "https://host/a@b:c"),
            ("/srv/a@b:c.git", "/srv/a@b:c.git"),
            ("../origin.git", "../origin.git"),
            ("origin", "origin"),
        ] {
            assert_eq!(without_user_info(address), shown);
            assert_eq!(
                secrets(&[address]).hide(address),
                shown,
                "the same for both"
            );
        }
    }

    #[test]
    fn what_git_says_is_shown_without_them_and_otherwise_word_for_word() {
        let alice = secrets(&["https://alice:s3c%40ret@host/team/b.git"]);
        for (said, shown) in [
            (
                "fatal: could not read Password for 'https://alice@host': terminal prompts disabled",
                "fatal: could not read Password for 'https://host': terminal prompts disabled",
            ),
            (
                "fatal: unable to access 'https://alice:s3c%40ret@host/team/b.git/': refused\n",
                "fatal: unable to access 'https://host/team/b.git/': refused\n",
            ),
            (
                "remote: Permission to team/b.git denied to alice.\nremote: s3c@ret, s3c%40ret",
                "remote: Permission to team/b.git denied to ***.\nremote: ***, ***",
            ),
            ("malice, alices and alice_2", "malice, alices and alice_2"),
            (
                "! [rejected] 1a2b -> main (fetch first)\n\thint: 50% of it",
                "! [rejected] 1a2b -> main (fetch first)\n\thint: 50% of it",
            ),
        ] {
            assert_eq!(alice.hide(said), shown);
        }

        // The word is everywhere in what Git says.
        let usual = secrets(&["git@host:team/b.git"]);
        let said = "git@host: Permission denied (publickey).\nsee git help push";
        let shown = "host: Permission denied (publickey).\nsee git help push";
        assert_eq!(usual.hide(said), shown);
        // A token as the user, with a password that says nothing.
        let token = secrets(&["https://ghp_1a2b:x@host/b"]);
        assert_eq!(token.hide("fix ghp_1a2b x"), "fix *** ***");
    }

    #[test]
    fn the_settings_of_git_say_where_a_branch_is_pushed_to() {
        let (_dir, repo) = repository();
        let target = || Remote::of(&repo, "main").expect("the settings");
        let place = || {
            let target = target()?;
            Some(format!("{}/{}", target.name(), target.branch()))
        };
        let set = |name: &str, value: &str| git(&repo, &["config", name, value]);
        assert_eq!(place(), None, "that there is a remote does not say it");
        set("branch.main.remote", ".");
        set("branch.main.merge", "refs/heads/other");
        assert_eq!(place(), None, "another branch of this repository");

        set("branch.main.remote", "origin");
        set("branch.main.merge", "refs/heads/trunk");
        assert_eq!(place().as_deref(), Some("origin/trunk"));
        let addresses = target().expect("a remote").addresses().join(" ");
        assert!(addresses.ends_with("/origin.git"), "{addresses}");

        git(
            &repo,
            &["remote", "add", "fork", "https://me:s3cret@host/fork"],
        );
        set("remote.pushDefault", "fork");
        assert_eq!(place().as_deref(), Some("fork/main"));
        set("branch.main.pushRemote", "origin");
        assert_eq!(place().as_deref(), Some("origin/trunk"));
        set("remote.fork.pushurl", "https://me:s3cret@other/fork");
        set("branch.main.pushRemote", "fork");
        let fork = target().expect("a remote");
        assert_eq!(fork.addresses(), ["https://other/fork"]);
        assert_eq!(fork.secrets.hide("me s3cret"), "*** ***");

        set("branch.main.pushRemote", "https://me:s3cret@host/fork");
        assert_eq!(place().as_deref(), Some("https://host/fork/main"));
        let shown = format!("{:?}", target());
        assert!(!shown.contains("s3cret"), "{shown}");

        // For Gerrit, whose review begins like this.
        set("branch.main.pushRemote", "origin");
        set("remote.origin.push", "refs/heads/main:refs/for/main");
        let refused = Remote::of(&repo, "main").expect_err("no branch");
        assert!(refused.to_string().contains("to refs/for/main on origin"));
    }

    #[test]
    fn a_push_address_of_its_own_is_asked_and_hidden() {
        let (dir, repo) = repository();
        let first = git(&repo, &["rev-parse", "HEAD"]);
        let second = commit(&repo, "second");
        let push_target = dir.path().join("push.git");
        git(
            dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&push_target)],
        );
        let first_at_push = format!("{first}:refs/heads/main");
        git(&repo, &["push", "-q", path(&push_target), &first_at_push]);
        git(
            &repo,
            &["config", "remote.origin.pushurl", path(&push_target)],
        );
        git(&repo, &["config", "branch.main.pushRemote", "origin"]);
        let target = Remote::of(&repo, "main").expect("settings").expect("set");
        assert_eq!(target.addresses(), [path(&push_target)]);
        assert_eq!(target.command_address(), path(&push_target));
        assert_eq!(target.commit(), Ok(Some(first)));
        // Without a push address of its own, the remote is asked at what it fetches from.
        git(&repo, &["config", "--unset", "remote.origin.pushurl"]);
        git(&repo, &["push", "-q", "-u", "origin", "main"]);
        let target = Remote::of(&repo, "main").expect("settings").expect("set");
        assert_eq!(target.commit(), Ok(Some(second)));

        // Several push addresses: the first is asked and shown, and secrets stay hidden.
        let pushurls = [
            "https://me:s3cret@first/push",
            "https://you:other@second/push",
        ];
        for pushurl in pushurls {
            git(
                &repo,
                &["config", "--add", "remote.origin.pushurl", pushurl],
            );
        }
        let target = Remote::of(&repo, "main").expect("settings").expect("set");
        assert_eq!(
            target.addresses(),
            ["https://first/push", "https://second/push"]
        );
        assert_eq!(target.command_address(), "https://first/push");
        assert_eq!(
            target.secrets.hide("me s3cret you other"),
            "*** *** *** ***"
        );
        let shown = format!("{:?}", target);
        assert!(
            !shown.contains("s3cret") && !shown.contains("other@"),
            "{shown}"
        );
    }

    #[test]
    fn a_command_address_keeps_the_user_that_an_ssh_address_needs_and_no_password() {
        let addressed = |address: &str| Remote {
            name: "origin".to_string(),
            ask_at: Some(address.to_string()),
            ..Remote::sample("origin")
        };
        let direct = |address: &str| Remote {
            name: address.to_string(),
            ..Remote::sample(address)
        };
        for (address, runnable) in [
            ("git@host:team/b.git", "git@host:team/b.git"),
            ("ssh://git@host/team/b.git", "ssh://git@host/team/b.git"),
            (
                "ssh://deploy@host:22/team/b.git",
                "ssh://deploy@host:22/team/b.git",
            ),
            (
                "[deploy@host:2222]:team/b.git",
                "[deploy@host:2222]:team/b.git",
            ),
            (
                "https://alice:s3cret@host/team/b.git",
                "https://host/team/b.git",
            ),
            (
                "ssh://alice:s3cret@host/team/b.git",
                "ssh://alice@host/team/b.git",
            ),
        ] {
            for target in [addressed(address), direct(address)] {
                assert_eq!(target.command_address(), runnable, "{address}");
                assert!(
                    !target.command_address().contains("s3cret"),
                    "{address}: {}",
                    target.command_address()
                );
            }
        }
        let named = Remote {
            ask_at: None,
            ..Remote::sample("origin")
        };
        assert_eq!(named.command_address(), "origin");
    }

    #[test]
    fn only_what_says_it_could_not_log_in_counts_as_a_password_problem() {
        for said in [
            "fatal: could not read Username for 'http://host': terminal prompts disabled",
            "fatal: could not read Password for 'http://alice@host': terminal prompts disabled",
            "fatal: Authentication failed for 'http://host/b.git/'",
            "git@host: Permission denied (publickey).\nfatal: Could not read from remote repository.",
            "Permission denied, please try again.",
            "fatal: unable to access 'http://host/': The requested URL returned error: 401",
            "remote: HTTP Basic: Access denied",
        ] {
            assert!(says_cannot_log_in(said), "{said}");
        }
        for said in [
            "error: failed to push some refs to '/tmp/origin.git'",
            "! [remote rejected] main -> main (pre-receive hook declined)",
            "fatal: unable to access 'http://host/': Could not resolve host: host",
            "fatal: unable to access 'http://host/': The requested URL returned error: 403",
            "Host key verification failed.",
            "remote: Permission to team/b.git denied to alice.",
        ] {
            assert!(!says_cannot_log_in(said), "{said}");
        }
    }

    #[test]
    fn the_settings_of_git_say_where_it_keeps_what_it_knows_of_the_remote() {
        let (_dir, repo) = repository();
        let kept = || tracking_branch(&repo, "main").expect("the settings");
        let set = |name: &str, value: &str| git(&repo, &["config", name, value]);
        assert_eq!(kept(), None, "nothing says where to push");
        set("branch.main.remote", "origin");
        set("branch.main.merge", "refs/heads/team/trunk");
        let usual = Some("refs/remotes/origin/team/trunk");
        assert_eq!(kept().as_deref(), usual);

        let fetch = "remote.origin.fetch";
        for (refspecs, place) in [
            (
                vec![
                    "+refs/heads/main:refs/remotes/origin/main",
                    "refs/heads/team/trunk:refs/mine/trunk",
                ],
                Some("refs/mine/trunk"),
            ),
            (
                vec!["+refs/heads/team/*:refs/team/*"],
                Some("refs/team/trunk"),
            ),
            (vec!["+refs/*:refs/*"], None),
            (
                vec![
                    "refs/heads/team/trunk:refs/tags/stable",
                    "+refs/heads/*:refs/remotes/origin/*",
                ],
                usual,
            ),
            (Vec::new(), None),
        ] {
            git(&repo, &["config", "--unset-all", fetch]);
            // So that there is something to remove the next time.
            git(&repo, &["config", "--add", fetch, "refs/heads/x:refs/x"]);
            for refspec in &refspecs {
                git(&repo, &["config", "--add", fetch, refspec]);
            }
            assert_eq!(kept().as_deref(), place, "{refspecs:?}");
        }

        // Git keeps nothing for one without a name.
        set("branch.main.pushRemote", "https://host/fork");
        assert_eq!(kept(), None);
    }

    #[test]
    fn a_push_address_of_its_own_is_where_the_branch_is_kept() {
        let (dir, repo) = repository();
        let set = |name: &str, value: &str| git(&repo, &["config", name, value]);
        set("branch.main.remote", "origin");
        set("branch.main.merge", "refs/heads/main");
        assert_eq!(
            tracking_branch(&repo, "main").expect("settings").as_deref(),
            Some("refs/remotes/origin/main")
        );
        let push = dir.path().join("push.git");
        git(
            dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&push)],
        );
        set("remote.origin.pushurl", path(&push));
        assert_eq!(
            tracking_branch(&repo, "main").expect("settings"),
            None,
            "nothing is known of the push address yet"
        );
        let target = Remote::of(&repo, "main")
            .expect("settings")
            .expect("a remote");
        let commit = git(&repo, &["rev-parse", "HEAD"]);
        target.note(Some(&commit)).expect("note where it is");
        let place = tracking_branch(&repo, "main")
            .expect("settings")
            .expect("kept");
        assert!(place.starts_with("refs/scrum/pushed/origin/"), "{place}");
        assert_eq!(rev_parse(&repo, &place).as_deref(), Some(commit.as_str()));

        // Another push address is not told by what was learned of this one.
        let other = dir.path().join("other.git");
        git(
            dir.path(),
            &["init", "-q", "--bare", "-b", "main", path(&other)],
        );
        set("remote.origin.pushurl", path(&other));
        assert_eq!(tracking_branch(&repo, "main").expect("settings"), None);

        // The fetch address itself needs no separate record.
        let origin = dir.path().join("origin.git");
        set("remote.origin.pushurl", path(&origin));
        assert_eq!(
            tracking_branch(&repo, "main").expect("settings").as_deref(),
            Some("refs/remotes/origin/main")
        );
    }

    #[test]
    fn another_ssh_user_of_the_push_address_is_another_place_and_no_password_is_kept() {
        let (_dir, repo) = repository();
        let set = |name: &str, value: &str| git(&repo, &["config", name, value]);
        set("branch.main.remote", "origin");
        set("branch.main.merge", "refs/heads/main");
        let commit = git(&repo, &["rev-parse", "HEAD"]);
        let notice = |address: &str| {
            set("remote.origin.pushurl", address);
            let target = Remote::of(&repo, "main")
                .expect("settings")
                .expect("a remote");
            target.note(Some(&commit)).expect("note where it is");
            target
        };
        for (first, another_user) in [
            ("git@host:team/a.git", "deploy@host:team/a.git"),
            ("ssh://git@host/team/b.git", "ssh://deploy@host/team/b.git"),
            (
                "ssh://git@host:2222/team/c.git",
                "ssh://deploy@host:2222/team/c.git",
            ),
        ] {
            notice(first);
            let kept = tracking_branch(&repo, "main").expect("settings");
            assert!(
                kept.as_deref()
                    .is_some_and(|place| place.starts_with("refs/scrum/pushed/")),
                "{first}: {kept:?}"
            );
            set("remote.origin.pushurl", another_user);
            assert_eq!(
                tracking_branch(&repo, "main").expect("settings"),
                None,
                "{first} and {another_user} are different places"
            );
        }

        // A password is no part of the place, and neither what is saved nor what is shown holds it.
        let stated = "ssh://alice:s3cret@host/team/pw.git";
        let target = notice(stated);
        let place = tracking_branch(&repo, "main")
            .expect("settings")
            .expect("kept");
        assert!(
            !place.contains("s3cret") && !place.contains("alice"),
            "{place}"
        );
        let saved = git(&repo, &["for-each-ref", "refs/scrum"]);
        assert!(
            !saved.contains("s3cret") && !saved.contains("alice"),
            "{saved}"
        );
        for shown in [
            target.addresses().join(" "),
            target.command_address(),
            format!("{target:?}"),
        ] {
            assert!(!shown.contains("s3cret"), "{shown}");
        }
        // Another password of the same address is the same place.
        set(
            "remote.origin.pushurl",
            "ssh://alice:other@host/team/pw.git",
        );
        assert_eq!(
            tracking_branch(&repo, "main").expect("settings").as_deref(),
            Some(place.as_str())
        );
    }

    #[test]
    fn without_a_commit_nothing_is_deleted() {
        let (_dir, repo) = repository();
        git(&repo, &["push", "-q", "-u", "origin", "main"]);
        let remote = Remote::of(&repo, "main").expect("settings").expect("set");
        for wrong in ["", "main", "HEAD", "--force"] {
            let failed = remote.push(wrong, &mut |_| {}).expect_err("no commit");
            assert!(matches!(failed, Failure::Git(_)), "{failed:?}");
        }
        assert!(remote.commit().expect("an answer").is_some());
    }

    #[test]
    fn a_push_that_takes_too_long_is_ended_with_its_hook() {
        let (dir, repo) = repository();
        git(&repo, &["config", "branch.main.pushRemote", "origin"]);
        let remote = Remote::of(&repo, "main").expect("settings").expect("set");
        let pid = dir.path().join("pid");
        let waits = for_at_most(60, dir.path());
        write_fake(
            repo.join(".git/hooks/pre-push"),
            format!(
                "#!/bin/sh\nprintf 'Really? '\necho $$ > {}\n{waits}\n",
                path(&pid)
            ),
        );

        with_enough_time(|limit| {
            let _ = std::fs::remove_file(&pid);
            let mut heard = Vec::new();
            let command = remote.command(&["push", "origin", "main"]);
            let ended = remote.tell(command, limit, &mut |text| heard.push(text.to_string()));
            assert_eq!(ended, Err(Ended::TimeIsUp(limit)));
            assert_gone(pid_in(&pid)?);
            // A question has no end of the line, and is heard while the hook waits. What the shell
            // may say about its end comes later, and on its own unless the limit was too short.
            (heard.first()? == "Really? ").then_some(())
        });
        assert_eq!(remote.commit(), Ok(None), "nothing has arrived");
    }
}
