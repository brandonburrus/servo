//! What bubblewrap's view of the files leaves open: abstract sockets, and system calls that
//! would undo the view or reach around it.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Seek as _, Write as _};

use landlock::{CompatLevel, Compatible as _, Ruleset, RulesetAttr as _, Scope};
use nix::sys::memfd::{MFdFlags, memfd_create};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule,
};
use servo_agent_plugin_sdk::{Error, Result};

/// The bit that marks a system call of the x32 ABI, which a 64-bit program can make as well.
#[cfg(target_arch = "x86_64")]
const X32: i64 = 0x4000_0000;

fn failed(what: &str, error: impl std::fmt::Display) -> Error {
    Error::Process(format!("could not {what} the sandbox: {error}"))
}

/// The filter that bubblewrap installs last, in the form it reads.
///
/// Every refusal says that the kernel does not have the call. Programs know how to go on from
/// that: the C library makes threads with `clone` where there is no `clone3`, whose flags a
/// filter cannot see.
pub(super) fn filter() -> Result<Vec<u8>> {
    let always = Vec::new;
    let when = |argument: u8, length: SeccompCmpArgLen, operator: SeccompCmpOp, value: u64| {
        SeccompCondition::new(argument, length, operator, value)
            .and_then(|condition| SeccompRule::new(vec![condition]))
    };
    let new_user = u64::from(libc::CLONE_NEWUSER.unsigned_abs());
    let makes_user = || {
        when(
            0,
            SeccompCmpArgLen::Qword,
            SeccompCmpOp::MaskedEq(new_user),
            new_user,
        )
    };
    let equals =
        |argument: u8, value: u64| when(argument, SeccompCmpArgLen::Dword, SeccompCmpOp::Eq, value);
    let rules =
        || -> std::result::Result<Vec<(i64, Vec<SeccompRule>)>, seccompiler::BackendError> {
            Ok(vec![
                // In a user namespace of its own, a command could mount over the view.
                (libc::SYS_unshare, vec![makes_user()?]),
                (libc::SYS_clone, vec![makes_user()?]),
                (libc::SYS_clone3, always()),
                (libc::SYS_setns, always()),
                // Hosts of virtual machines listen there. On WSL, Windows does.
                (
                    libc::SYS_socket,
                    vec![equals(0, libc::AF_VSOCK.unsigned_abs().into())?],
                ),
                // It opens sockets without `socket`.
                (libc::SYS_io_uring_setup, always()),
                (libc::SYS_io_uring_enter, always()),
                (libc::SYS_io_uring_register, always()),
                // The kernel's keys belong to the session, not to a namespace.
                (libc::SYS_keyctl, always()),
                (libc::SYS_add_key, always()),
                (libc::SYS_request_key, always()),
                // They type into a terminal.
                (
                    libc::SYS_ioctl,
                    vec![
                        equals(1, 0x5412)?, // TIOCSTI
                        equals(1, 0x541c)?, // TIOCLINUX
                    ],
                ),
            ])
        };
    let rules = rules().map_err(|error| failed("write the filter of", error))?;
    let mut all: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    for (call, rule) in rules {
        #[cfg(target_arch = "x86_64")]
        all.insert(call | X32, rule.clone());
        all.insert(call, rule);
    }
    let errno = SeccompAction::Errno(libc::ENOSYS.unsigned_abs());
    let program: BpfProgram = std::env::consts::ARCH
        .try_into()
        .and_then(|arch| SeccompFilter::new(all, SeccompAction::Allow, errno, arch))
        .and_then(TryInto::try_into)
        .map_err(|error: seccompiler::BackendError| failed("write the filter of", error))?;
    let mut bytes = Vec::with_capacity(program.len() * 8);
    for step in &program {
        bytes.extend(step.code.to_ne_bytes());
        bytes.extend([step.jt, step.jf]);
        bytes.extend(step.k.to_ne_bytes());
    }
    Ok(bytes)
}

/// A file in memory that holds `bytes`, which the next program started inherits.
///
/// One that another thread starts at the same moment gets it too, which tells it only what
/// its own sandbox is made of.
pub(super) fn handed_over(bytes: &[u8]) -> Result<File> {
    let file = memfd_create(c"servo-sandbox", MFdFlags::empty());
    let mut file = File::from(file.map_err(|error| failed("set up", error))?);
    file.write_all(bytes)
        .and_then(|()| file.rewind())
        .map_err(|error| failed("set up", error))?;
    Ok(file)
}

/// Call `start` on a thread that cannot reach the abstract sockets of anything outside of it.
/// What it starts cannot either, and Servo's own threads stay as they are.
///
/// Kernels before 6.12 have no such limit, and the command starts without.
pub(super) fn apart<T: Send>(start: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    let runtime = tokio::runtime::Handle::try_current().ok();
    std::thread::scope(|scope| {
        let started = scope.spawn(|| {
            let _runtime = runtime.as_ref().map(tokio::runtime::Handle::enter);
            Ruleset::default()
                .set_compatibility(CompatLevel::BestEffort)
                .scope(Scope::AbstractUnixSocket)
                .and_then(Ruleset::create)
                .and_then(|rules| rules.restrict_self())
                .map_err(|error| failed("close the sockets of", error))?;
            start()
        });
        started
            .join()
            .unwrap_or_else(|_| Err(failed("start a command in", "a thread stopped")))
    })
}
