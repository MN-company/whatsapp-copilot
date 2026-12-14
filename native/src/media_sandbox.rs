//! Restrictions inherited across exec by timeout and FFmpeg.
//! Not a full read-filesystem sandbox: the dynamic loader needs library access.
use anyhow::{Result,ensure};
#[cfg(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64")))]
mod linux{
 use libc::{sock_filter,sock_fprog};
 use std::io;
 pub(super) fn filter()->Vec<sock_filter>{
  #[cfg(target_arch="x86_64")]const ARCH:u32=0xc000003e;
  #[cfg(target_arch="aarch64")]const ARCH:u32=0xc00000b7;
  const LD:u16=0x20;const EQ:u16=0x15;const SET:u16=0x45;const RET:u16=6;
  const ALLOW:u32=0x7fff0000;const DENY:u32=0x00050000|libc::EPERM as u32;
  let ins=|code,jt,jf,k|sock_filter{code,jt,jf,k};
  let mut f=vec![ins(LD,0,0,4),ins(EQ,1,0,ARCH),ins(RET,0,0,0x80000000),ins(LD,0,0,0)];
  #[cfg(target_arch="x86_64")]{f.extend([ins(SET,0,1,0x40000000),ins(RET,0,0,DENY)]);}
  let deny=[
   libc::SYS_socket,libc::SYS_socketpair,libc::SYS_connect,libc::SYS_bind,libc::SYS_listen,libc::SYS_accept,libc::SYS_accept4,
   libc::SYS_ptrace,libc::SYS_process_vm_readv,libc::SYS_process_vm_writev,libc::SYS_pidfd_getfd,libc::SYS_bpf,libc::SYS_io_uring_setup,
   libc::SYS_mount,libc::SYS_umount2,libc::SYS_unshare,libc::SYS_setns,libc::SYS_open_by_handle_at,libc::SYS_openat2,
   libc::SYS_unlinkat,libc::SYS_renameat,libc::SYS_renameat2,libc::SYS_mkdirat,libc::SYS_linkat,libc::SYS_symlinkat,
   libc::SYS_truncate,libc::SYS_ftruncate,libc::SYS_fchmod,libc::SYS_fchmodat,libc::SYS_fchown,libc::SYS_fchownat,libc::SYS_mknodat
  ];
  for nr in deny{f.extend([ins(EQ,0,1,nr as u32),ins(RET,0,0,DENY)]);}
  #[cfg(target_arch="x86_64")]for nr in [libc::SYS_creat,libc::SYS_unlink,libc::SYS_rename,libc::SYS_mkdir,libc::SYS_rmdir,libc::SYS_link,libc::SYS_symlink,libc::SYS_chmod,libc::SYS_chown,libc::SYS_mknod]{f.extend([ins(EQ,0,1,nr as u32),ins(RET,0,0,DENY)]);}
  let write_flags=(libc::O_WRONLY|libc::O_RDWR|libc::O_CREAT|libc::O_TRUNC|libc::O_APPEND|(libc::O_TMPFILE & !libc::O_DIRECTORY))as u32;
  let mut opens=vec![(libc::SYS_openat,32u32)];
  #[cfg(target_arch="x86_64")]opens.push((libc::SYS_open,24));
  for (nr,offset) in opens{f.extend([ins(EQ,0,4,nr as u32),ins(LD,0,0,offset),ins(SET,0,1,write_flags),ins(RET,0,0,DENY),ins(RET,0,0,ALLOW)]);}
  f.push(ins(RET,0,0,ALLOW));f
 }
 pub(super) fn install(f:&[sock_filter])->io::Result<()>{
  let prog=sock_fprog{len:f.len()as u16,filter:f.as_ptr()as *mut sock_filter};
  let zero=libc::rlimit{rlim_cur:0,rlim_max:0};
  unsafe{
   if libc::setrlimit(libc::RLIMIT_CORE,&zero)!=0||libc::setrlimit(libc::RLIMIT_FSIZE,&zero)!=0||
    libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)!=0||
    libc::prctl(libc::PR_SET_SECCOMP,libc::SECCOMP_MODE_FILTER,&prog as *const sock_fprog)!=0{return Err(io::Error::last_os_error())}
  }Ok(())
 }
}
#[cfg(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64")))]
pub(crate) fn prepare(cmd:&mut std::process::Command)->Result<()>{
 use std::os::unix::process::CommandExt;
 let filter=linux::filter();
 // No allocation in the post-fork child.
 unsafe{cmd.pre_exec(move||linux::install(&filter));}Ok(())
}
#[cfg(not(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64"))))]
pub(crate) fn prepare(_: &mut std::process::Command)->Result<()>{anyhow::bail!("media sandbox requires supported Linux")}
pub(crate) fn self_test()->Result<()>{
 #[cfg(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64")))]{
  linux::install(&linux::filter())?;
  unsafe{
   let fd=libc::socket(libc::AF_INET,libc::SOCK_STREAM,0);
   if fd>=0{libc::close(fd);anyhow::bail!("media network restriction failed")}
   ensure!(std::io::Error::last_os_error().raw_os_error()==Some(libc::EPERM),"media network restriction inconclusive");
   let fd=libc::open(c"/dev/null".as_ptr(),libc::O_WRONLY);
   if fd>=0{libc::close(fd);anyhow::bail!("media write restriction failed")}
   ensure!(std::io::Error::last_os_error().raw_os_error()==Some(libc::EPERM),"media write restriction inconclusive");
  }
  println!("media-sandbox: socket creation and write opens denied; read filesystem isolation not asserted");Ok(())
 }
 #[cfg(not(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64"))))]
 anyhow::bail!("media sandbox requires supported Linux")
}
