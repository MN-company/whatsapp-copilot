//! Fail-closed Linux syscall sandbox for untrusted document workers.
//! Enter after program loading and before reading any document bytes.
use anyhow::{Result,ensure};
#[cfg(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64")))]
pub(crate) fn enter()->Result<()>{
    use libc::{sock_filter,sock_fprog};
    // Prevent any accidental inheritance of service files or sockets.
    let fds=std::fs::read_dir("/proc/self/fd")?.filter_map(|e|e.ok())
        .filter_map(|e|e.file_name().to_str().and_then(|v|v.parse::<i32>().ok()))
        .filter(|fd|*fd>2).collect::<Vec<_>>();
    for fd in fds{unsafe{libc::close(fd);}}
    #[cfg(target_arch="x86_64")]const ARCH:u32=0xc000003e;
    #[cfg(target_arch="aarch64")]const ARCH:u32=0xc00000b7;
    const LOAD:u16=0x20;const EQ:u16=0x15;const RET:u16=0x06;
    const ALLOW:u32=0x7fff0000;const DENY:u32=0x00050000|libc::EPERM as u32;
    const KILL:u32=0x80000000;
    let ins=|code,jt,jf,k|sock_filter{code,jt,jf,k};
    let mut filter=vec![ins(LOAD,0,0,4),ins(EQ,1,0,ARCH),ins(RET,0,0,KILL),ins(LOAD,0,0,0)];
    // No path opens, socket creation, exec, process creation, signals to other
    // processes, ptrace, or privilege/namespace operations. Only stdio pipes,
    // memory, local synchronization and process exit remain usable.
    let syscalls=[
        libc::SYS_read,libc::SYS_write,libc::SYS_readv,libc::SYS_writev,libc::SYS_close,
        libc::SYS_fstat,libc::SYS_lseek,libc::SYS_mmap,libc::SYS_mprotect,libc::SYS_munmap,
        libc::SYS_mremap,libc::SYS_madvise,libc::SYS_brk,libc::SYS_futex,libc::SYS_clock_gettime,
        libc::SYS_getrandom,libc::SYS_rt_sigaction,libc::SYS_rt_sigprocmask,libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,libc::SYS_sched_yield,libc::SYS_getpid,libc::SYS_gettid,
        libc::SYS_exit,libc::SYS_exit_group,libc::SYS_fcntl,libc::SYS_ioctl,libc::SYS_getrusage
    ];
    for nr in syscalls{filter.push(ins(EQ,0,1,nr as u32));filter.push(ins(RET,0,0,ALLOW));}
    filter.push(ins(RET,0,0,DENY));
    let prog=sock_fprog{len:filter.len() as u16,filter:filter.as_mut_ptr()};
    unsafe{
        ensure!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)==0,"document sandbox unavailable");
        ensure!(libc::prctl(libc::PR_SET_SECCOMP,libc::SECCOMP_MODE_FILTER,&prog as *const sock_fprog)==0,"document sandbox unavailable");
    }
    Ok(())
}
#[cfg(not(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64"))))]
pub(crate) fn enter()->Result<()>{anyhow::bail!("document sandbox requires supported Linux")}
pub(crate) fn self_test()->Result<()>{
    enter()?;
    ensure!(std::fs::File::open("/dev/null").is_err(),"document sandbox filesystem check failed");
    #[cfg(target_os="linux")]unsafe{
        let fd=libc::socket(libc::AF_INET,libc::SOCK_STREAM,0);
        if fd>=0{libc::close(fd);anyhow::bail!("document sandbox network check failed");}
        ensure!(std::io::Error::last_os_error().raw_os_error()==Some(libc::EPERM),"document sandbox network check inconclusive");
    }
    println!("document-sandbox: filesystem and network denied");
    Ok(())
}
