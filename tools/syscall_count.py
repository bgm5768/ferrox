#!/usr/bin/env python3
"""(48단계) Ferrox가 가진 리눅스 시스템 호출을 세요.

  python3 tools/syscall_count.py              소스에서 세기(커널을 켜지 않아요)
  python3 tools/syscall_count.py --list       없는 번호의 이름도 모두
  python3 tools/syscall_count.py --probe 파일 게스트에서 돌린 `csysmisc probe`의 출력과 맞춰 보기
  python3 tools/syscall_count.py --table      (46단계) docs/SYSCALLS.md를 다시 만들기
  python3 tools/syscall_count.py --check      (46단계) docs/SYSCALLS.md가 지금 소스와 같은지 보기(다르면 1로 끝나요)

소스에서 세는 법: 디스패치 표(linux.rs의 call, linuxext.rs의 handles, compat.rs가 부르는 모듈들의 call)에서
`match` 갈래의 맨 앞에 나온 번호(글자 그대로의 수 또는 nr::이름)만 모아요. 갈래의 몸이 ENOSYS뿐이면 빼고,
무엇을 부탁해도 오류만 주는 것(예: PKU가 없는 pkey_alloc)도 "always fails"로 따로 적고 세지 않아요.
같은 번호는 한 번만 세고, x86_64 표(0~462)에 없는 번호는 세지 않아요. 그래서 실제보다 많이 셀 수 없어요:
부르는 길이 없는 상수나, 주석·문자열 속의 수, 다른 match의 수는 들어가지 않아요.

표의 "일부만"과 메모는 소스에서 뽑을 수 없어서 아래 PARTIAL, NOTES, REFUSED에 손으로 적어요. 번호가 그 상태가
아니게 되면(지웠거나, 늘 거절하던 것이 되게 됐으면) --table과 --check가 메모를 고치라고 말해요.
"""
import re
import sys
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "kernel", "src")

NAMES = """read write open close stat fstat lstat poll lseek mmap mprotect munmap brk rt_sigaction rt_sigprocmask rt_sigreturn
ioctl pread64 pwrite64 readv writev access pipe select sched_yield mremap msync mincore madvise shmget shmat shmctl dup dup2 pause
nanosleep getitimer alarm setitimer getpid sendfile socket connect accept sendto recvfrom sendmsg recvmsg shutdown bind listen
getsockname getpeername socketpair setsockopt getsockopt clone fork vfork execve exit wait4 kill uname semget semop semctl shmdt
msgget msgsnd msgrcv msgctl fcntl flock fsync fdatasync truncate ftruncate getdents getcwd chdir fchdir rename mkdir rmdir creat
link unlink symlink readlink chmod fchmod chown fchown lchown umask gettimeofday getrlimit getrusage sysinfo times ptrace getuid
syslog getgid setuid setgid geteuid getegid setpgid getppid getpgrp setsid setreuid setregid getgroups setgroups setresuid
getresuid setresgid getresgid getpgid setfsuid setfsgid getsid capget capset rt_sigpending rt_sigtimedwait rt_sigqueueinfo
rt_sigsuspend sigaltstack utime mknod uselib personality ustat statfs fstatfs sysfs getpriority setpriority sched_setparam
sched_getparam sched_setscheduler sched_getscheduler sched_get_priority_max sched_get_priority_min sched_rr_get_interval mlock
munlock mlockall munlockall vhangup modify_ldt pivot_root _sysctl prctl arch_prctl adjtimex setrlimit chroot sync acct settimeofday
mount umount2 swapon swapoff reboot sethostname setdomainname iopl ioperm create_module init_module delete_module get_kernel_syms
query_module quotactl nfsservctl getpmsg putpmsg afs_syscall tuxcall security gettid readahead setxattr lsetxattr fsetxattr getxattr
lgetxattr fgetxattr listxattr llistxattr flistxattr removexattr lremovexattr fremovexattr tkill time futex sched_setaffinity
sched_getaffinity set_thread_area io_setup io_destroy io_getevents io_submit io_cancel get_thread_area lookup_dcookie epoll_create
epoll_ctl_old epoll_wait_old remap_file_pages getdents64 set_tid_address restart_syscall semtimedop fadvise64 timer_create
timer_settime timer_gettime timer_getoverrun timer_delete clock_settime clock_gettime clock_getres clock_nanosleep exit_group
epoll_wait epoll_ctl tgkill utimes vserver mbind set_mempolicy get_mempolicy mq_open mq_unlink mq_timedsend mq_timedreceive
mq_notify mq_getsetattr kexec_load waitid add_key request_key keyctl ioprio_set ioprio_get inotify_init inotify_add_watch
inotify_rm_watch migrate_pages openat mkdirat mknodat fchownat futimesat newfstatat unlinkat renameat linkat symlinkat readlinkat
fchmodat faccessat pselect6 ppoll unshare set_robust_list get_robust_list splice tee sync_file_range vmsplice move_pages utimensat
epoll_pwait signalfd timerfd_create eventfd fallocate timerfd_settime timerfd_gettime accept4 signalfd4 eventfd2 epoll_create1 dup3
pipe2 inotify_init1 preadv pwritev rt_tgsigqueueinfo perf_event_open recvmmsg fanotify_init fanotify_mark prlimit64
name_to_handle_at open_by_handle_at clock_adjtime syncfs sendmmsg setns getcpu process_vm_readv process_vm_writev kcmp finit_module
sched_setattr sched_getattr renameat2 seccomp getrandom memfd_create kexec_file_load bpf execveat userfaultfd membarrier mlock2
copy_file_range preadv2 pwritev2 pkey_mprotect pkey_alloc pkey_free statx io_pgetevents rseq""".split()
NAMES = dict(enumerate(NAMES))
for i, n in enumerate("""pidfd_send_signal io_uring_setup io_uring_enter io_uring_register open_tree move_mount fsopen fsconfig fsmount
fspick pidfd_open clone3 close_range openat2 pidfd_getfd faccessat2 process_madvise epoll_pwait2 mount_setattr quotactl_fd
landlock_create_ruleset landlock_add_rule landlock_restrict_self memfd_secret process_mrelease futex_waitv set_mempolicy_home_node
cachestat fchmodat2 map_shadow_stack futex_wake futex_wait futex_requeue statmount listmount lsm_get_self_attr lsm_set_self_attr
lsm_list_modules mseal""".split()):
    NAMES[424 + i] = n
assert NAMES[334] == "rseq" and NAMES[462] == "mseal" and NAMES[231] == "exit_group" and NAMES[302] == "prlimit64"

# (46단계) docs/SYSCALLS.md의 메모. 커널 소스를 읽고 본 것만 적어요.
# PARTIAL: 답하지만 플래그·명령·인자 일부가 안 되거나, 받기만 하고 하지 않는 것이 있어요("일부만").
SEND = "MSG_DONTWAIT와 MSG_NOSIGNAL만 봐요. MSG_OOB도 보통 데이터로 나가요."
RECV = "MSG_OOB는 인터넷 소켓이면 EINVAL이에요. AF_UNIX의 MSG_OOB와 MSG_ERRQUEUE는 몰라서 보통 데이터를 읽어요."
SENDMSG = SEND + " 인터넷 소켓의 제어 메시지(IP_PKTINFO 등)는 안 봐요."
RECVMSG = RECV + " 제어 메시지는 AF_UNIX의 것과 IPv6 홉 제한만 줘요."
OPEN = "O_SYNC, O_DSYNC, O_DIRECT, O_ASYNC, O_NOATIME은 받기만 하고 지키지 않아요. O_TMPFILE은 EISDIR이에요."
FSYNC = "fd를 보지 않고 늘 모든 디스크를 비워요. 없는 fd여도 성공이라고 답해요."
SEMOP = "SEM_UNDO는 받기만 해요. 프로세스가 끝나도 되돌리지 않아요."
LIMIT = "CPU, FSIZE, DATA, NPROC, NOFILE, AS, MSGQUEUE만 지켜요. STACK, CORE, MEMLOCK 등은 적어 두기만 해요. NOFILE은 4096까지예요."
MLOCK = "스왑이 없어서 페이지가 쫓겨나지는 않아요. 하지만 주소를 확인하지 않고, 페이지를 미리 붙이지도 않아요."
FSID = "파일용 번호가 따로 없어서 {0}를 바꿔요. 파일 말고 다른 권한도 함께 바뀌어요."
MKNOD = "보통 파일과 FIFO만 만들어요. 장치와 소켓은 EPERM이에요."
ADJ = "ADJ_OFFSET은 조금씩이 아니라 한 번에 옮겨요. ADJ_FREQUENCY와 상태(PLL)는 적어 두기만 해요. ADJ_TICK은 EINVAL이에요."
NEWNS = "마운트, UTS, IPC 이름 공간만 돼요. user, pid, net, cgroup, time은 EINVAL이에요."
SETXATTR = "user., trusted., security. 이름만 돼요. security.capability와 POSIX ACL(system.)은 EOPNOTSUPP예요."
RWF = "RWF_NOWAIT와 RWF_HIPRI는 받기만 해요."
PARTIAL = {
    2: OPEN,
    8: "SEEK_DATA와 SEEK_HOLE은 EINVAL이에요. 디렉터리는 맨 앞으로만 옮겨요.",
    9: "디스크 파일은 쓰기 가능한 MAP_SHARED가 ENODEV이고, 읽기용 MAP_SHARED는 붙일 때의 사본이에요. MAP_32BIT, MAP_HUGETLB, MAP_LOCKED, "
       "MAP_POPULATE, MAP_GROWSDOWN은 받기만 해요. 주소 귀띔은 안 봐요.",
    10: "붙어 있지 않은 주소가 섞여도 ENOMEM 대신 성공이라고 답해요.",
    16: "터미널, 소켓, RTC와 FIONREAD, FIONBIO만 알아요. 모르는 것은 ENOTTY예요. TIOCEXCL, TCXONC, TCSBRK는 받기만 해요.",
    23: "남은 시간은 시간이 다 됐을 때만 0으로 적어요. 먼저 준비되면 timeout을 그대로 둬요.",
    25: "익명 매핑만 늘려요(파일·공유는 ENOMEM). MREMAP_DONTUNMAP은 EINVAL이에요.",
    28: "DONTNEED와 POPULATE_*는 진짜로 하고, 귀띔(WILLNEED, FREE, HUGEPAGE 등)은 받기만 해요. 고칠 수 있는 파일 사본의 DONTNEED, "
        "REMOVE, DONTFORK, WIPEONFORK, MERGEABLE은 EINVAL이에요.",
    29: "SHM_HUGETLB는 받기만 해요. 보통 페이지로 줘요.",
    30: "SHM_EXEC은 받기만 해요. 실행할 수 없게 붙여요.",
    41: "AF_INET, AF_INET6, AF_UNIX와 NETLINK_ROUTE만 있어요. raw 소켓은 ICMP만 돼요.",
    44: SEND,
    45: RECV,
    46: SENDMSG,
    47: RECVMSG,
    54: "SO_KEEPALIVE, SO_LINGER, SO_SNDBUF, SO_RCVBUF, TCP_NODELAY가 아닌 TCP 옵션, IP 옵션(멀티캐스트 가입도), 대부분의 IPV6 옵션은 "
        "받기만 해요. AF_UNIX는 SO_PASSCRED 말고 모두 받기만 해요(SO_RCVTIMEO도).",
    55: "모르는 옵션은 ENOPROTOOPT예요. 버퍼 크기는 늘 정해진 값이고 SO_LINGER는 늘 0이에요.",
    56: NEWNS + " 프로세스끼리 메모리, 파일 표, cwd를 함께 쓰기도 EINVAL이에요(스레드는 돼요. vfork 방식은 메모리를 베껴요). CLONE_PTRACE와 CLONE_IO는 받기만 해요.",
    61: "WNOHANG, WUNTRACED, WCONTINUED, __WALL, __WCLONE만 봐요. 다른 옵션은 EINVAL 없이 무시해요. rusage는 CPU 시간만 채워요.",
    62: "pid -1(모두에게 보내기)은 EPERM이에요.",
    65: SEMOP,
    70: "MSG_COPY는 EINVAL이에요.",
    72: "번호 복사, FD·FL 플래그, 잠금(POSIX·OFD), 파이프 크기(64 KiB까지), memfd 봉인만 돼요. F_SETOWN, F_SETLEASE, F_NOTIFY 등은 EINVAL이에요. "
        "F_SETFL은 O_APPEND와 O_NONBLOCK만 바꾸고 나머지는 말없이 무시해요.",
    74: FSYNC,
    75: FSYNC,
    79: "폴더 이름을 적어 두고 돌려줘요. 그 폴더(나 위 폴더)의 이름이 바뀌거나 지워져도 옛 경로예요(리눅스는 새 경로나 ENOENT).",
    96: "둘째 인자(시간대)는 채우지 않아요.",
    98: "CPU 시간만 재요. 커널에서 쓴 시간도 사용자 칸에 들어가요. 최대 메모리, 폴트, 문맥 전환 수는 0이에요.",
    99: "공유 메모리와 버퍼 칸은 늘 0이에요.",
    100: "커널 시간 칸은 늘 0이에요. 사용자 칸에 함께 들어가요.",
    101: "SYSEMU, PEEKSIGINFO, SECCOMP_GET_FILTER와 하드웨어 중단점은 EIO예요. 레지스터 묶음은 PRSTATUS와 PRFPREG만 돼요. "
         "SUSPEND_SECCOMP는 EPERM이에요.",
    103: "콘솔 출력 끄기·켜기·수준(6~8)은 받기만 해요.",
    109: "그 그룹이 같은 세션에 있는지, 자식이 이미 exec했는지 보지 않고 바꿔요.",
    122: FSID.format("euid"),
    123: FSID.format("egid"),
    126: "root의 힘을 나누지 못해요. 지금 가진 것과 똑같이 정하는 것만 되고 나머지는 EPERM이에요.",
    131: "SS_AUTODISARM은 받기만 해요.",
    133: MKNOD,
    135: "묻기, 보통 리눅스(0), 주소 무작위 끄기(ADDR_NO_RANDOMIZE)만 돼요. 나머지는 EINVAL이에요.",
    141: "nice 값을 적어 두기만 해요. 스케줄러는 보지 않아요. 스레드 하나만 바꿀 수는 없어요.",
    142: "우선순위 0만 받아요. 나머지는 EINVAL이에요.",
    144: "OTHER, BATCH, IDLE을 적어 두기만 하고 똑같이 다뤄요. FIFO와 RR은 EPERM이에요. SCHED_RESET_ON_FORK는 받기만 해요.",
    146: "SCHED_DEADLINE은 EINVAL이에요. FIFO와 RR의 범위는 알려 주지만 그 정책은 못 써요.",
    147: "SCHED_DEADLINE은 EINVAL이에요. FIFO와 RR의 범위는 알려 주지만 그 정책은 못 써요.",
    148: "늘 100 ms라고 답해요. 스케줄러의 시간 조각은 20 ms예요.",
    149: MLOCK,
    151: MLOCK,
    157: "PDEATHSIG, DUMPABLE, NAME, SECCOMP, CHILD_SUBREAPER, NO_NEW_PRIVS를 해요. TIMERSLACK은 적어 두기만 해요. 능력을 하나씩 "
         "버리거나 남기는 것은 EPERM, 모르는 것은 EINVAL이에요.",
    158: "ARCH_SET_FS와 ARCH_GET_FS만 돼요. 나머지(GS, CPUID, CET)는 EINVAL이에요.",
    159: ADJ,
    160: LIMIT,
    164: "시간대는 안 봐요. 시간대만 주면 아무 일도 하지 않고 성공이라고 답해요.",
    165: "tmpfs, ramfs, proc, sysfs, devtmpfs, myfs, bind, remount만 돼요. nosuid는 지켜요. noatime, tmpfs의 size=, 그 밖의 옵션과 proc·sysfs·devtmpfs의 "
         "ro는 받기만 해요. rbind는 맨 위 하나만 붙여요. MS_MOVE와 MS_SHARED는 EINVAL이에요.",
    166: "MNT_EXPIRE와 UMOUNT_NOFOLLOW는 받기만 해요. MNT_FORCE는 MNT_DETACH와 같아요.",
    169: "끄기와 다시 켜기만 해요. Ctrl+Alt+Del 켜기·끄기는 받기만 하고, 나머지는 EINVAL이에요.",
    188: SETXATTR,
    189: SETXATTR,
    190: SETXATTR,
    202: "WAIT, WAKE, REQUEUE, CMP_REQUEUE, WAKE_OP, WAIT_BITSET, WAKE_BITSET만 돼요. 비트 집합은 가리지 않고 모두로 봐요. PI 잠금은 ENOSYS예요.",
    203: "성공이라고 답하지만 CPU를 묶지 않아요.",
    204: "늘 켜진 CPU 모두라고 답해요. pid는 안 봐요.",
    220: SEMOP,
    221: "늘 성공이라고 답하고 아무 일도 하지 않아요. fd도 안 봐요.",
    222: "REALTIME, MONOTONIC, BOOTTIME과 내 CPU 시계만 돼요. _ALARM 시계는 EOPNOTSUPP, TAI는 EINVAL이에요.",
    228: "TAI, _ALARM 시계, 다른 프로세스의 CPU 시계는 EINVAL이에요.",
    229: "늘 10 ms(커널 틱)라고 답해요. 시계 번호는 안 봐요.",
    230: "시계 번호를 확인하지 않아요. TIMER_ABSTIME이면 REALTIME 말고는 모두(CPU 시계나 없는 번호도) 부팅 뒤 시간으로 봐요.",
    233: "EPOLLEXCLUSIVE와 EPOLLWAKEUP은 받기만 해요.",
    244: "SIGEV_THREAD는 EINVAL이에요.",
    247: "__WNOTHREAD는 받기만 해요. 다섯째 인자 rusage는 채우지 않아요.",
    251: "값을 적어 두기만 해요. 디스크 순서는 바뀌지 않아요.",
    254: "IN_EXCL_UNLINK는 받기만 해요.",
    257: OPEN,
    259: MKNOD,
    265: "AT_EMPTY_PATH(열어 둔 파일에 이름 주기)는 ENOENT예요.",
    272: NEWNS,
    285: "늘리기와 KEEP_SIZE만 해요(램디스크 파일 끝 뒤의 KEEP_SIZE는 EOPNOTSUPP). 구멍 내기, 당기기, 0으로 채우기는 EOPNOTSUPP예요.",
    286: "TFD_TIMER_CANCEL_ON_SET은 받기만 해요. 시계를 바꿔도 ECANCELED가 오지 않아요.",
    293: "O_CLOEXEC와 O_NONBLOCK만 지켜요. O_DIRECT(패킷 모드)는 받기만 해요.",
    299: "한 통씩 recvmsg와 같아요. " + RECVMSG,
    302: LIMIT,
    305: "REALTIME만 돼요. " + ADJ,
    306: FSYNC,
    307: "한 통씩 sendmsg와 같아요. " + SENDMSG,
    308: "/proc/<pid>/ns의 마운트, UTS, IPC만 돼요. pidfd로 들어가기는 EINVAL이에요.",
    312: "KCMP_EPOLL_TFD는 EOPNOTSUPP예요.",
    314: "OTHER, BATCH, IDLE과 nice를 적어 두기만 해요. FIFO, RR, DEADLINE은 EPERM, RESET_ON_FORK와 UTIL_CLAMP는 EINVAL이에요.",
    316: "RENAME_WHITEOUT은 EINVAL이에요.",
    317: "strict, filter, GET_ACTION_AVAIL만 돼요. 사용자 알림(NEW_LISTENER)은 EINVAL이에요.",
    319: "MFD_HUGETLB는 EINVAL이에요.",
    322: "AT_SYMLINK_NOFOLLOW를 받기만 하고 링크를 따라가요.",
    324: "RSEQ 명령과 CPU 하나만 고르기는 EINVAL이에요(QUERY도 없다고 답해요).",
    325: MLOCK,
    327: RWF,
    328: RWF + " RWF_APPEND는 성공이라고 답하지만 끝이 아니라 준 위치에 써요. RWF_DSYNC와 RWF_SYNC는 장치의 쓰기 캐시를 비우지 않아요.",
    329: "키 -1만 돼요(mprotect와 같아요). 다른 키는 EINVAL이에요.",
    332: "만든 시각(btime)과 마운트 번호는 주지 않아요(돌려주는 마스크에도 없다고 적어요).",
    424: "플래그는 0만 돼요.",
    434: "PIDFD_THREAD는 EINVAL이에요.",
    435: "clone과 같아요. set_tid는 EPERM, CLONE_INTO_CGROUP은 EINVAL이에요.",
    436: "CLOSE_RANGE_UNSHARE는 받기만 해요. 표를 떼지 않고 닫아서 다른 스레드의 번호도 닫혀요.",
    437: "O_TMPFILE은 EOPNOTSUPP, RESOLVE_CACHED는 EAGAIN이에요. 받기만 하는 플래그는 openat과 같아요.",
}
# NOTES: 할 일을 다 하지만("답함") 알아 두면 좋은 것
NOTES = {
    26: "쓸 수 있는 공유 매핑은 램디스크 파일의 페이지 그 자체라 늘 맞아 있어요. 그래서 부탁이 옳은지만 봐요.",
    31: "SHM_LOCK은 스왑이 없어서 할 일이 없어요.",
    35: "커널 틱(10 ms) 단위로 깨어나요.",
    58: "부모 메모리를 함께 쓰지 않고 베껴요. 부모는 자식이 exec하거나 끝날 때까지 자요.",
    140: "적어 둔 nice를 돌려줘요. 스케줄러는 그 값을 보지 않아요.",
    150: "스왑이 없어서 할 일이 없어요. 주소는 확인하지 않아요.",
    152: "스왑이 없어서 할 일이 없어요.",
    191: "POSIX ACL(system.)은 EOPNOTSUPP예요.",
    192: "POSIX ACL(system.)은 EOPNOTSUPP예요.",
    193: "POSIX ACL(system.)은 EOPNOTSUPP예요.",
    252: "적어 둔 값을 돌려줘요. 디스크 순서는 그 값을 보지 않아요.",
    275: "페이지를 넘기지 않고 복사해요.",
    276: "페이지를 넘기지 않고 복사해요.",
    277: "쓰기는 시스템 호출이 끝날 때 이미 장치에 가 있어서 인자만 봐요. 장치의 쓰기 캐시는 fsync가 비워요.",
    278: "페이지를 넘기지 않고 복사해요. SPLICE_F_GIFT도요.",
    295: "위치가 -1이면 EINVAL 대신 지금 위치를 써요.",
    296: "위치가 -1이면 EINVAL 대신 지금 위치를 써요.",
    310: "한 번에 16 MiB까지 옮겨요.",
    311: "한 번에 16 MiB까지 옮겨요.",
    318: "한 번에 64 KiB까지 줘요. 플래그는 안 봐요.",
}
# REFUSED: 무엇을 부탁해도 거절하는 것("늘 거절")의 오류
REFUSED = {
    303: "EOPNOTSUPP예요. 파일 손잡이를 만들지 않아요.",
    304: "EOPNOTSUPP예요. 파일 손잡이를 만들지 않아요.",
    330: "ENOSPC예요(인자가 틀리면 EINVAL). CPU의 PKU 기능을 켜지 않아요.",
    331: "EINVAL이에요. CPU의 PKU 기능을 켜지 않아요.",
}

NOT_THERE = re.compile(r"^(Some\()?(Err\((crate::syscall::)?(SysError|E)::NoSys\)|None)\)?,?$")


def strip(text):
    """주석과 문자열·글자를 같은 길이의 빈칸으로(괄호 짝을 셀 수 있게)."""
    out, i, n = [], 0, len(text)
    while i < n:
        two = text[i:i + 2]
        if two == "//":
            j = text.find("\n", i)
            j = n if j < 0 else j
        elif two == "/*":
            j = text.find("*/", i) + 2
        elif text[i] == '"':
            j = i + 1
            while text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            j += 1
        elif text[i] == "'" and re.match(r"'(\\.[^']*|[^\\'])'", text[i:]):
            j = i + re.match(r"'(\\.[^']*|[^\\'])'", text[i:]).end()
        else:
            out.append(text[i])
            i += 1
            continue
        out.append(re.sub(r"[^\n]", " ", text[i:j]))
        i = j
    return "".join(out)


def block(text, at):
    """at 뒤의 첫 { 부터 짝이 맞는 } 까지의 안쪽"""
    i = text.index("{", at)
    depth = 0
    for j in range(i, len(text)):
        if text[j] == "{":
            depth += 1
        elif text[j] == "}":
            depth -= 1
            if depth == 0:
                return text[i + 1:j]
    raise ValueError("unbalanced braces")


def arms(body):
    """match 몸통을 (무늬, 몸) 목록으로"""
    out, i, n = [], 0, len(body)
    while True:
        # 무늬: 깊이 0의 => 까지
        depth, j = 0, i
        while j < n - 1 and not (depth == 0 and body[j:j + 2] == "=>"):
            depth += body[j] in "([{"
            depth -= body[j] in ")]}"
            j += 1
        if j >= n - 1:
            return out
        pattern = body[i:j].strip()
        j += 2
        while j < n and body[j].isspace():
            j += 1
        start, depth = j, 0
        braced = body[j] == "{"
        while j < n:
            ch = body[j]
            depth += ch in "([{"
            depth -= ch in ")]}"
            j += 1
            if depth == 0 and (ch == "," or (braced and ch == "}")):
                break
        out.append((pattern, body[start:j].strip()))
        while j < n and body[j] in ", \n\t":
            j += 1
        i = j


def consts(text):
    return {m[1]: int(m[2].replace("_", ""), 0) for m in re.finditer(r"const ([A-Z][A-Z0-9_]*): u64 = (0x[0-9a-fA-F_]+|[0-9_]+);", text)}


def numbers(pattern, names):
    """무늬 `nr::A | nr::B`, `222`, `188..=199`, `n @ (1 | 2)`, `329 if ...` 의 번호들"""
    pattern = re.split(r"\bif\b", pattern)[0]
    pattern = re.sub(r"^\s*\w+\s*@", "", pattern).replace("(", " ").replace(")", " ")
    got = set()
    for part in pattern.split("|"):
        part = part.strip()
        m = re.fullmatch(r"(.+?)\.\.=(.+)", part)
        ends = [part] if not m else [m[1].strip(), m[2].strip()]
        vals = []
        for e in ends:
            e = e.split("::")[-1]
            if re.fullmatch(r"0x[0-9a-fA-F_]+|[0-9][0-9_]*", e):
                vals.append(int(e.replace("_", ""), 0))
            elif e in names:
                vals.append(names[e])
        if len(vals) == len(ends):
            got.update(range(vals[0], vals[-1] + 1))
    return got


def call_arms(path, fn):
    """함수 fn의 첫 match(번호로 나누는 것) 갈래들"""
    text = strip(open(path, encoding="utf-8").read())
    m = re.search(r"\bfn %s\b[^;{]*\{" % fn, text)
    if not m:
        return []
    body = block(text, m.start())
    names = consts(text)
    k = re.search(r"\bmatch (number|n|nr|regs\.rax|regs\.orig_rax)\b[^{]*\{", body)
    if not k:
        return []
    return [(numbers(p, names), b) for p, b in arms(block(body, k.start()))]


def only_fails(body):
    """몸이 오류 상수뿐인가요(Ok도, 다른 함수 부르기도 없어요)"""
    rest = re.sub(r"\b(\w+::)*SysError::\w+", "", body)
    rest = re.sub(r"\b(Err|Some)\s*\(", "(", rest)
    return "Err" in body and not re.search(r"\bOk\b|\w+\s*\(|\?", rest)


def dispatch():
    """번호를 나누는 (파일, 함수)들. 앞에 있는 것이 먼저 답해요."""
    tables = [("linux.rs", "call"), ("linuxext.rs", "call")]
    # compat.rs가 부르는 모듈들, 그리고 그 모듈이 모르는 번호를 넘기는 모듈들
    queue = ["compat"]
    for mod in queue:
        text = open(os.path.join(SRC, mod + ".rs"), encoding="utf-8").read()
        for sub in re.findall(r"crate::(\w+)::call\(number, regs\)", text):
            if sub not in queue:
                queue.append(sub)
                tables.append((sub + ".rs", "call"))
    return tables


def one_line(body):
    return re.sub(r"\s+", " ", body.strip().strip("{}").strip())


def implemented():
    have, fails = {}, set()
    for name, fn in dispatch():
        path = os.path.join(SRC, name)
        for nums, body in call_arms(path, fn):
            one = one_line(body)
            if NOT_THERE.match(one):
                continue
            for n in nums:
                if n not in NAMES:
                    continue
                if only_fails(one):
                    fails.add(n)
                else:
                    have.setdefault(n, name)
    # linuxext는 handles에도 있어야 불려요.
    ext = strip(open(os.path.join(SRC, "linuxext.rs"), encoding="utf-8").read())
    listed = set()
    body = block(ext, ext.index("fn handles"))
    names = consts(ext)
    for w in re.findall(r"\b[A-Z][A-Z0-9_]+\b", body):
        if w in names:
            listed.add(names[w])
    have = {n: f for n, f in have.items() if f != "linuxext.rs" or n in listed}
    return have, sorted(n for n in fails if n not in have)


def places(have, fails):
    """번호 -> 일하는 파일. 갈래가 다른 모듈의 함수 하나를 부르는 것뿐이면 그 모듈, 아니면 번호를 나누는 파일이에요."""
    out = {}
    for name, fn in dispatch():
        path = os.path.join(SRC, name)
        alias = {m[2]: m[1] for m in re.finditer(r"use crate::(\w+) as (\w+);", open(path, encoding="utf-8").read())}
        for nums, body in call_arms(path, fn):
            one = one_line(body)
            if NOT_THERE.match(one):
                continue
            refuses = only_fails(one)
            m = re.match(r"(?:crate::)?(\w+)::\w+\(", one)
            mod = alias.get(m[1], m[1]) if m and ";" not in one else ""
            file = next((f for f in (mod + ".rs", mod + "/mod.rs") if mod and os.path.exists(os.path.join(SRC, f))), name)
            for n in nums:
                if n in (fails if refuses else have):
                    out.setdefault(n, file)
    return out


def table():
    """(docs/SYSCALLS.md의 글, 낡은 메모에 대한 불평들)"""
    have, fails = implemented()
    where = places(have, fails)
    stale = ["%d(%s): PARTIAL에 메모가 있는데 이제 답하는 번호가 아니에요" % (n, NAMES.get(n)) for n in PARTIAL if n not in have]
    stale += ["%d(%s): NOTES에 메모가 있는데 이제 답하는 번호가 아니에요" % (n, NAMES.get(n)) for n in NOTES if n not in have]
    stale += ["%d(%s): PARTIAL과 NOTES에 둘 다 있어요" % (n, NAMES.get(n)) for n in NOTES if n in PARTIAL]
    stale += ["%d(%s): REFUSED에 메모가 있는데 이제 늘 거절하는 번호가 아니에요" % (n, NAMES.get(n)) for n in REFUSED if n not in fails]
    rows, count = [], dict.fromkeys(MEANING, 0)
    for n in sorted(NAMES):
        if n in have:
            state, memo = ("일부만", PARTIAL[n]) if n in PARTIAL else ("답함", NOTES.get(n, ""))
        elif n in fails:
            state, memo = "늘 거절", REFUSED.get(n, "")
        else:
            state, memo = "없음", ""
        count[state] += 1
        file = "`%s`" % where[n] if n in where else ""
        rows.append("| %d | %s | %s | %s | %s |" % (n, NAMES[n], state, file, memo))
    head = [
        "<!-- 자동으로 만든 파일이에요. 손으로 고치지 마세요. python3 tools/syscall_count.py --table -->",
        "# 시스템 호출 표",
        "",
        "**자동으로 만든 파일이에요. 손으로 고치지 마세요.** 커널 소스와 `tools/syscall_count.py`의 메모에서 만들어요.",
        "",
        "```",
        "python3 tools/syscall_count.py --table   # 다시 만들기",
        "python3 tools/syscall_count.py --check   # 지금 소스와 같은지 보기",
        "```",
        "",
        "리눅스 x86_64의 번호 0~462에서 비어 있는 335~423을 뺀 %d개예요. `답함`과 `일부만`을 더하면 %d개예요." % (len(NAMES), len(have)),
        "",
        "| 상태 | 개수 | 뜻 |",
        "|---|---:|---|",
    ]
    head += ["| %s | %d | %s |" % (s, count[s], MEANING[s]) for s in MEANING]
    head += [
        "",
        "- 파일은 `kernel/src/` 아래예요. 일하는 함수가 있는 파일이고, 몇 줄이면 번호를 나누는 파일이에요.",
        "- \"받기만 해요\"는 성공이라고 답하지만 그대로 해 주지는 않는다는 뜻이에요.",
        "- 메모는 사람이 소스를 읽고 적었어요. `답함`은 적어 둘 빈틈을 아직 찾지 못했다는 뜻이에요. 모든 경우를 리눅스와 견주지는 않았어요.",
        "- 모르는 플래그를 리눅스처럼 `EINVAL`로 거르지 않는 호출이 더 있어요(`dup3`, `unlinkat`, `linkat`, `statx` 등). 그것만으로는 `일부만`이라고 적지 않았어요.",
        "",
        "| 번호 | 이름 | 상태 | 파일 | 메모 |",
        "|---:|---|---|---|---|",
    ]
    return "\n".join(head + rows) + "\n", stale


MEANING = {
    "답함": "커널이 그 일을 해요",
    "일부만": "플래그·명령·인자 일부가 안 되거나, 받기만 하고 하지 않는 것이 있어요",
    "늘 거절": "번호는 알지만 무엇을 부탁해도 오류를 줘요",
    "없음": "`ENOSYS`",
}
DOC = os.path.join(ROOT, "docs", "SYSCALLS.md")


def write_table():
    text, stale = table()
    if stale:
        print("메모(PARTIAL, NOTES, REFUSED)를 먼저 고쳐 주세요. 표는 쓰지 않았어요.\n  " + "\n  ".join(stale))
        return 1
    with open(DOC, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print("docs/SYSCALLS.md를 썼어요.")
    return 0


def check_table():
    text, stale = table()
    for s in stale:
        print("낡은 메모: " + s)
    if not os.path.exists(DOC):
        print("docs/SYSCALLS.md가 없어요. python3 tools/syscall_count.py --table 로 만들어요.")
        return 1
    with open(DOC, encoding="utf-8", newline="") as f:
        doc = f.read()
    if doc == text:
        if not stale:
            print("docs/SYSCALLS.md가 소스와 같아요.")
        return 1 if stale else 0

    def split(t):
        rows, rest = {}, []
        for line in t.splitlines():
            m = re.match(r"\| (\d+) \|", line)
            if m and int(m[1]) not in rows:
                rows[int(m[1])] = line
            else:
                rest.append(line)
        return rows, rest

    (old, old_rest), (new, new_rest) = split(doc), split(text)
    for n in sorted(old.keys() | new.keys()):
        if old.get(n) != new.get(n):
            print("%d(%s)이 달라요.\n  문서: %s\n  소스: %s" % (n, NAMES.get(n), old.get(n, "줄이 없어요"), new.get(n, "없는 번호예요")))
    for line in old_rest:
        if line not in new_rest:
            print("문서에만 있는 줄: " + line)
    for line in new_rest:
        if line not in old_rest:
            print("소스로 만들면 있는 줄: " + line)
    print("docs/SYSCALLS.md가 소스와 달라요. python3 tools/syscall_count.py --table 로 다시 만들어요.")
    return 1


def main():
    if "--table" in sys.argv:
        return write_table()
    if "--check" in sys.argv:
        return check_table()
    have, fails = implemented()
    missing = [n for n in sorted(NAMES) if n not in have and n not in fails]
    per = {}
    for f in have.values():
        per[f] = per.get(f, 0) + 1
    print("implemented: %d of %d (x86_64, 0-462)" % (len(have), len(NAMES)))
    print("by file: " + ", ".join("%s %d" % (f, c) for f, c in sorted(per.items(), key=lambda x: -x[1])))
    print("always fails (not counted): " + (" ".join("%d:%s" % (n, NAMES[n]) for n in fails) or "none"))
    if "--list" in sys.argv:
        print("missing: " + " ".join("%d:%s" % (n, NAMES[n]) for n in missing))
    if "--probe" in sys.argv:
        text = open(sys.argv[sys.argv.index("--probe") + 1], encoding="utf-8", errors="replace").read()
        m = re.search(r"probe-missing:([0-9 ]*)", text)
        if not m:
            print("no probe-missing line in the file")
            return 1
        said = {int(x) for x in m[1].split()}
        k = re.search(r"probe-skipped:([0-9 ]*)", text)
        skipped = {int(x) for x in k[1].split()} if k else set()
        wrong = sorted(n for n in have if n in said)
        extra = sorted(n for n in missing if n not in said and n not in skipped)
        print("runtime ENOSYS but counted: %s" % (" ".join("%d:%s" % (n, NAMES[n]) for n in wrong) or "none"))
        print("answered at run time but not counted: %s" % (" ".join("%d:%s" % (n, NAMES[n]) for n in extra) or "none"))
        return 1 if wrong else 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
