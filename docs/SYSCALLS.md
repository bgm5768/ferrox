<!-- 자동으로 만든 파일이에요. 손으로 고치지 마세요. python3 tools/syscall_count.py --table -->
# 시스템 호출 표

**자동으로 만든 파일이에요. 손으로 고치지 마세요.** 커널 소스와 `tools/syscall_count.py`의 메모에서 만들어요.

```
python3 tools/syscall_count.py --table   # 다시 만들기
python3 tools/syscall_count.py --check   # 지금 소스와 같은지 보기
```

리눅스 x86_64의 번호 0~462에서 비어 있는 335~423을 뺀 374개예요. `답함`과 `일부만`을 더하면 285개예요.

| 상태 | 개수 | 뜻 |
|---|---:|---|
| 답함 | 183 | 커널이 그 일을 해요 |
| 일부만 | 102 | 플래그·명령·인자 일부가 안 되거나, 받기만 하고 하지 않는 것이 있어요 |
| 늘 거절 | 4 | 번호는 알지만 무엇을 부탁해도 오류를 줘요 |
| 없음 | 85 | `ENOSYS` |

- 파일은 `kernel/src/` 아래예요. 일하는 함수가 있는 파일이고, 몇 줄이면 번호를 나누는 파일이에요.
- "받기만 해요"는 성공이라고 답하지만 그대로 해 주지는 않는다는 뜻이에요.
- 메모는 사람이 소스를 읽고 적었어요. `답함`은 적어 둘 빈틈을 아직 찾지 못했다는 뜻이에요. 모든 경우를 리눅스와 견주지는 않았어요.
- 모르는 플래그를 리눅스처럼 `EINVAL`로 거르지 않는 호출이 더 있어요(`dup3`, `unlinkat`, `linkat`, `statx` 등). 그것만으로는 `일부만`이라고 적지 않았어요.

| 번호 | 이름 | 상태 | 파일 | 메모 |
|---:|---|---|---|---|
| 0 | read | 답함 | `linux.rs` |  |
| 1 | write | 답함 | `linux.rs` |  |
| 2 | open | 일부만 | `linuxfs.rs` | O_SYNC, O_DSYNC, O_DIRECT, O_ASYNC, O_NOATIME은 받기만 하고 지키지 않아요. O_TMPFILE은 EISDIR이에요. |
| 3 | close | 답함 | `syscall.rs` |  |
| 4 | stat | 답함 | `linuxfs.rs` |  |
| 5 | fstat | 답함 | `linuxfs.rs` |  |
| 6 | lstat | 답함 | `linuxfs.rs` |  |
| 7 | poll | 답함 | `linux.rs` |  |
| 8 | lseek | 일부만 | `linux.rs` | SEEK_DATA와 SEEK_HOLE은 EINVAL이에요. 디렉터리는 맨 앞으로만 옮겨요. |
| 9 | mmap | 일부만 | `linux.rs` | 디스크 파일은 쓰기 가능한 MAP_SHARED가 ENODEV이고, 읽기용 MAP_SHARED는 붙일 때의 사본이에요. MAP_32BIT, MAP_HUGETLB, MAP_LOCKED, MAP_POPULATE, MAP_GROWSDOWN은 받기만 해요. 주소 귀띔은 안 봐요. |
| 10 | mprotect | 일부만 | `linux.rs` | 붙어 있지 않은 주소가 섞여도 ENOMEM 대신 성공이라고 답해요. |
| 11 | munmap | 답함 | `linux.rs` |  |
| 12 | brk | 답함 | `linux.rs` |  |
| 13 | rt_sigaction | 답함 | `linux.rs` |  |
| 14 | rt_sigprocmask | 답함 | `linux.rs` |  |
| 15 | rt_sigreturn | 답함 | `signal.rs` |  |
| 16 | ioctl | 일부만 | `linux.rs` | 터미널, 소켓, RTC와 FIONREAD, FIONBIO만 알아요. 모르는 것은 ENOTTY예요. TIOCEXCL, TCXONC, TCSBRK는 받기만 해요. |
| 17 | pread64 | 답함 | `linux.rs` |  |
| 18 | pwrite64 | 답함 | `linux.rs` |  |
| 19 | readv | 답함 | `linux.rs` |  |
| 20 | writev | 답함 | `linux.rs` |  |
| 21 | access | 답함 | `linuxfs.rs` |  |
| 22 | pipe | 답함 | `linux.rs` |  |
| 23 | select | 일부만 | `linux.rs` | 남은 시간은 시간이 다 됐을 때만 0으로 적어요. 먼저 준비되면 timeout을 그대로 둬요. |
| 24 | sched_yield | 답함 | `linux.rs` |  |
| 25 | mremap | 일부만 | `sysmisc.rs` | 익명 매핑만 늘려요(파일·공유는 ENOMEM). MREMAP_DONTUNMAP은 EINVAL이에요. |
| 26 | msync | 답함 | `sysmisc.rs` | 쓸 수 있는 공유 매핑은 램디스크 파일의 페이지 그 자체라 늘 맞아 있어요. 그래서 부탁이 옳은지만 봐요. |
| 27 | mincore | 답함 | `fsmisc.rs` |  |
| 28 | madvise | 일부만 | `sysmisc.rs` | DONTNEED와 POPULATE_*는 진짜로 하고, 귀띔(WILLNEED, FREE, HUGEPAGE 등)은 받기만 해요. 고칠 수 있는 파일 사본의 DONTNEED, REMOVE, DONTFORK, WIPEONFORK, MERGEABLE은 EINVAL이에요. |
| 29 | shmget | 일부만 | `sysvipc.rs` | SHM_HUGETLB는 받기만 해요. 보통 페이지로 줘요. |
| 30 | shmat | 일부만 | `sysvipc.rs` | SHM_EXEC은 받기만 해요. 실행할 수 없게 붙여요. |
| 31 | shmctl | 답함 | `sysvipc.rs` | SHM_LOCK은 스왑이 없어서 할 일이 없어요. |
| 32 | dup | 답함 | `syscall.rs` |  |
| 33 | dup2 | 답함 | `linux.rs` |  |
| 34 | pause | 답함 | `linux.rs` |  |
| 35 | nanosleep | 답함 | `linux.rs` | 커널 틱(10 ms) 단위로 깨어나요. |
| 36 | getitimer | 답함 | `linux.rs` |  |
| 37 | alarm | 답함 | `linux.rs` |  |
| 38 | setitimer | 답함 | `linux.rs` |  |
| 39 | getpid | 답함 | `linux.rs` |  |
| 40 | sendfile | 답함 | `fsmisc.rs` |  |
| 41 | socket | 일부만 | `socket.rs` | AF_INET, AF_INET6, AF_UNIX와 NETLINK_ROUTE만 있어요. raw 소켓은 ICMP만 돼요. |
| 42 | connect | 답함 | `socket.rs` |  |
| 43 | accept | 답함 | `socket.rs` |  |
| 44 | sendto | 일부만 | `socket.rs` | MSG_DONTWAIT와 MSG_NOSIGNAL만 봐요. MSG_OOB도 보통 데이터로 나가요. |
| 45 | recvfrom | 일부만 | `socket.rs` | MSG_OOB는 인터넷 소켓이면 EINVAL이에요. AF_UNIX의 MSG_OOB와 MSG_ERRQUEUE는 몰라서 보통 데이터를 읽어요. |
| 46 | sendmsg | 일부만 | `socket.rs` | MSG_DONTWAIT와 MSG_NOSIGNAL만 봐요. MSG_OOB도 보통 데이터로 나가요. 인터넷 소켓의 제어 메시지(IP_PKTINFO 등)는 안 봐요. |
| 47 | recvmsg | 일부만 | `socket.rs` | MSG_OOB는 인터넷 소켓이면 EINVAL이에요. AF_UNIX의 MSG_OOB와 MSG_ERRQUEUE는 몰라서 보통 데이터를 읽어요. 제어 메시지는 AF_UNIX의 것과 IPv6 홉 제한만 줘요. |
| 48 | shutdown | 답함 | `socket.rs` |  |
| 49 | bind | 답함 | `socket.rs` |  |
| 50 | listen | 답함 | `socket.rs` |  |
| 51 | getsockname | 답함 | `socket.rs` |  |
| 52 | getpeername | 답함 | `socket.rs` |  |
| 53 | socketpair | 답함 | `socket.rs` |  |
| 54 | setsockopt | 일부만 | `socket.rs` | SO_KEEPALIVE, SO_LINGER, SO_SNDBUF, SO_RCVBUF, TCP_NODELAY가 아닌 TCP 옵션, IP 옵션(멀티캐스트 가입도), 대부분의 IPV6 옵션은 받기만 해요. AF_UNIX는 SO_PASSCRED 말고 모두 받기만 해요(SO_RCVTIMEO도). |
| 55 | getsockopt | 일부만 | `socket.rs` | 모르는 옵션은 ENOPROTOOPT예요. 버퍼 크기는 늘 정해진 값이고 SO_LINGER는 늘 0이에요. |
| 56 | clone | 일부만 | `linux.rs` | 마운트, UTS, IPC 이름 공간만 돼요. user, pid, net, cgroup, time은 EINVAL이에요. 프로세스끼리 메모리, 파일 표, cwd를 함께 쓰기도 EINVAL이에요(스레드는 돼요. vfork 방식은 메모리를 베껴요). CLONE_PTRACE와 CLONE_IO는 받기만 해요. |
| 57 | fork | 답함 | `syscall.rs` |  |
| 58 | vfork | 답함 | `linux.rs` | 부모 메모리를 함께 쓰지 않고 베껴요. 부모는 자식이 exec하거나 끝날 때까지 자요. |
| 59 | execve | 답함 | `linux.rs` |  |
| 60 | exit | 답함 | `scheduler.rs` |  |
| 61 | wait4 | 일부만 | `linux.rs` | WNOHANG, WUNTRACED, WCONTINUED, __WALL, __WCLONE만 봐요. 다른 옵션은 EINVAL 없이 무시해요. rusage는 CPU 시간만 채워요. |
| 62 | kill | 일부만 | `linux.rs` | pid -1(모두에게 보내기)은 EPERM이에요. |
| 63 | uname | 답함 | `linux.rs` |  |
| 64 | semget | 답함 | `sysvipc.rs` |  |
| 65 | semop | 일부만 | `sysvipc.rs` | SEM_UNDO는 받기만 해요. 프로세스가 끝나도 되돌리지 않아요. |
| 66 | semctl | 답함 | `sysvipc.rs` |  |
| 67 | shmdt | 답함 | `sysvipc.rs` |  |
| 68 | msgget | 답함 | `sysvipc.rs` |  |
| 69 | msgsnd | 답함 | `sysvipc.rs` |  |
| 70 | msgrcv | 일부만 | `sysvipc.rs` | MSG_COPY는 EINVAL이에요. |
| 71 | msgctl | 답함 | `sysvipc.rs` |  |
| 72 | fcntl | 일부만 | `linux.rs` | 번호 복사, FD·FL 플래그, 잠금(POSIX·OFD), 파이프 크기(64 KiB까지), memfd 봉인만 돼요. F_SETOWN, F_SETLEASE, F_NOTIFY 등은 EINVAL이에요. F_SETFL은 O_APPEND와 O_NONBLOCK만 바꾸고 나머지는 말없이 무시해요. |
| 73 | flock | 답함 | `fsmisc.rs` |  |
| 74 | fsync | 일부만 | `vfs.rs` | fd를 보지 않고 늘 모든 디스크를 비워요. 없는 fd여도 성공이라고 답해요. |
| 75 | fdatasync | 일부만 | `vfs.rs` | fd를 보지 않고 늘 모든 디스크를 비워요. 없는 fd여도 성공이라고 답해요. |
| 76 | truncate | 답함 | `linuxfs.rs` |  |
| 77 | ftruncate | 답함 | `linuxfs.rs` |  |
| 78 | getdents | 답함 | `linuxfs.rs` |  |
| 79 | getcwd | 일부만 | `linuxfs.rs` | 폴더 이름을 적어 두고 돌려줘요. 그 폴더(나 위 폴더)의 이름이 바뀌거나 지워져도 옛 경로예요(리눅스는 새 경로나 ENOENT). |
| 80 | chdir | 답함 | `linuxfs.rs` |  |
| 81 | fchdir | 답함 | `linuxfs.rs` |  |
| 82 | rename | 답함 | `linuxfs.rs` |  |
| 83 | mkdir | 답함 | `linuxfs.rs` |  |
| 84 | rmdir | 답함 | `linuxfs.rs` |  |
| 85 | creat | 답함 | `linuxfs.rs` |  |
| 86 | link | 답함 | `linuxfs.rs` |  |
| 87 | unlink | 답함 | `linuxfs.rs` |  |
| 88 | symlink | 답함 | `linuxfs.rs` |  |
| 89 | readlink | 답함 | `linuxfs.rs` |  |
| 90 | chmod | 답함 | `linuxfs.rs` |  |
| 91 | fchmod | 답함 | `linuxfs.rs` |  |
| 92 | chown | 답함 | `linuxfs.rs` |  |
| 93 | fchown | 답함 | `linuxfs.rs` |  |
| 94 | lchown | 답함 | `linuxfs.rs` |  |
| 95 | umask | 답함 | `linuxfs.rs` |  |
| 96 | gettimeofday | 일부만 | `linux.rs` | 둘째 인자(시간대)는 채우지 않아요. |
| 97 | getrlimit | 답함 | `linux.rs` |  |
| 98 | getrusage | 일부만 | `sysmisc.rs` | CPU 시간만 재요. 커널에서 쓴 시간도 사용자 칸에 들어가요. 최대 메모리, 폴트, 문맥 전환 수는 0이에요. |
| 99 | sysinfo | 일부만 | `linux.rs` | 공유 메모리와 버퍼 칸은 늘 0이에요. |
| 100 | times | 일부만 | `sysmisc.rs` | 커널 시간 칸은 늘 0이에요. 사용자 칸에 함께 들어가요. |
| 101 | ptrace | 일부만 | `ptrace.rs` | SYSEMU, PEEKSIGINFO, SECCOMP_GET_FILTER와 하드웨어 중단점은 EIO예요. 레지스터 묶음은 PRSTATUS와 PRFPREG만 돼요. SUSPEND_SECCOMP는 EPERM이에요. |
| 102 | getuid | 답함 | `linux.rs` |  |
| 103 | syslog | 일부만 | `linux.rs` | 콘솔 출력 끄기·켜기·수준(6~8)은 받기만 해요. |
| 104 | getgid | 답함 | `linux.rs` |  |
| 105 | setuid | 답함 | `linuxfs.rs` |  |
| 106 | setgid | 답함 | `linuxfs.rs` |  |
| 107 | geteuid | 답함 | `linux.rs` |  |
| 108 | getegid | 답함 | `linux.rs` |  |
| 109 | setpgid | 일부만 | `syscall.rs` | 그 그룹이 같은 세션에 있는지, 자식이 이미 exec했는지 보지 않고 바꿔요. |
| 110 | getppid | 답함 | `linux.rs` |  |
| 111 | getpgrp | 답함 | `linux.rs` |  |
| 112 | setsid | 답함 | `linux.rs` |  |
| 113 | setreuid | 답함 | `linuxfs.rs` |  |
| 114 | setregid | 답함 | `linuxfs.rs` |  |
| 115 | getgroups | 답함 | `linuxfs.rs` |  |
| 116 | setgroups | 답함 | `linuxfs.rs` |  |
| 117 | setresuid | 답함 | `linuxfs.rs` |  |
| 118 | getresuid | 답함 | `linuxfs.rs` |  |
| 119 | setresgid | 답함 | `linuxfs.rs` |  |
| 120 | getresgid | 답함 | `linuxfs.rs` |  |
| 121 | getpgid | 답함 | `linux.rs` |  |
| 122 | setfsuid | 일부만 | `linuxfs.rs` | 파일용 번호가 따로 없어서 euid를 바꿔요. 파일 말고 다른 권한도 함께 바뀌어요. |
| 123 | setfsgid | 일부만 | `linuxfs.rs` | 파일용 번호가 따로 없어서 egid를 바꿔요. 파일 말고 다른 권한도 함께 바뀌어요. |
| 124 | getsid | 답함 | `linux.rs` |  |
| 125 | capget | 답함 | `seccomp.rs` |  |
| 126 | capset | 일부만 | `seccomp.rs` | root의 힘을 나누지 못해요. 지금 가진 것과 똑같이 정하는 것만 되고 나머지는 EPERM이에요. |
| 127 | rt_sigpending | 답함 | `linux.rs` |  |
| 128 | rt_sigtimedwait | 답함 | `linux.rs` |  |
| 129 | rt_sigqueueinfo | 답함 | `ptimer.rs` |  |
| 130 | rt_sigsuspend | 답함 | `linux.rs` |  |
| 131 | sigaltstack | 일부만 | `linux.rs` | SS_AUTODISARM은 받기만 해요. |
| 132 | utime | 답함 | `linuxfs.rs` |  |
| 133 | mknod | 일부만 | `linuxfs.rs` | 보통 파일과 FIFO만 만들어요. 장치와 소켓은 EPERM이에요. |
| 134 | uselib | 없음 |  |  |
| 135 | personality | 일부만 | `seccomp.rs` | 묻기, 보통 리눅스(0), 주소 무작위 끄기(ADDR_NO_RANDOMIZE)만 돼요. 나머지는 EINVAL이에요. |
| 136 | ustat | 없음 |  |  |
| 137 | statfs | 답함 | `linuxfs.rs` |  |
| 138 | fstatfs | 답함 | `linuxfs.rs` |  |
| 139 | sysfs | 없음 |  |  |
| 140 | getpriority | 답함 | `linux.rs` | 적어 둔 nice를 돌려줘요. 스케줄러는 그 값을 보지 않아요. |
| 141 | setpriority | 일부만 | `linux.rs` | nice 값을 적어 두기만 해요. 스케줄러는 보지 않아요. 스레드 하나만 바꿀 수는 없어요. |
| 142 | sched_setparam | 일부만 | `linuxext.rs` | 우선순위 0만 받아요. 나머지는 EINVAL이에요. |
| 143 | sched_getparam | 답함 | `linuxext.rs` |  |
| 144 | sched_setscheduler | 일부만 | `linuxext.rs` | OTHER, BATCH, IDLE을 적어 두기만 하고 똑같이 다뤄요. FIFO와 RR은 EPERM이에요. SCHED_RESET_ON_FORK는 받기만 해요. |
| 145 | sched_getscheduler | 답함 | `linuxext.rs` |  |
| 146 | sched_get_priority_max | 일부만 | `linuxext.rs` | SCHED_DEADLINE은 EINVAL이에요. FIFO와 RR의 범위는 알려 주지만 그 정책은 못 써요. |
| 147 | sched_get_priority_min | 일부만 | `linuxext.rs` | SCHED_DEADLINE은 EINVAL이에요. FIFO와 RR의 범위는 알려 주지만 그 정책은 못 써요. |
| 148 | sched_rr_get_interval | 일부만 | `linuxext.rs` | 늘 100 ms라고 답해요. 스케줄러의 시간 조각은 20 ms예요. |
| 149 | mlock | 일부만 | `linuxext.rs` | 스왑이 없어서 페이지가 쫓겨나지는 않아요. 하지만 주소를 확인하지 않고, 페이지를 미리 붙이지도 않아요. |
| 150 | munlock | 답함 | `linuxext.rs` | 스왑이 없어서 할 일이 없어요. 주소는 확인하지 않아요. |
| 151 | mlockall | 일부만 | `linuxext.rs` | 스왑이 없어서 페이지가 쫓겨나지는 않아요. 하지만 주소를 확인하지 않고, 페이지를 미리 붙이지도 않아요. |
| 152 | munlockall | 답함 | `linuxext.rs` | 스왑이 없어서 할 일이 없어요. |
| 153 | vhangup | 없음 |  |  |
| 154 | modify_ldt | 없음 |  |  |
| 155 | pivot_root | 없음 |  |  |
| 156 | _sysctl | 없음 |  |  |
| 157 | prctl | 일부만 | `seccomp.rs` | PDEATHSIG, DUMPABLE, NAME, SECCOMP, CHILD_SUBREAPER, NO_NEW_PRIVS를 해요. TIMERSLACK은 적어 두기만 해요. 능력을 하나씩 버리거나 남기는 것은 EPERM, 모르는 것은 EINVAL이에요. |
| 158 | arch_prctl | 일부만 | `linux.rs` | ARCH_SET_FS와 ARCH_GET_FS만 돼요. 나머지(GS, CPUID, CET)는 EINVAL이에요. |
| 159 | adjtimex | 일부만 | `linux.rs` | ADJ_OFFSET은 조금씩이 아니라 한 번에 옮겨요. ADJ_FREQUENCY와 상태(PLL)는 적어 두기만 해요. ADJ_TICK은 EINVAL이에요. |
| 160 | setrlimit | 일부만 | `linux.rs` | CPU, FSIZE, DATA, NPROC, NOFILE, AS, MSGQUEUE만 지켜요. STACK, CORE, MEMLOCK 등은 적어 두기만 해요. NOFILE은 4096까지예요. |
| 161 | chroot | 답함 | `linuxfs.rs` |  |
| 162 | sync | 답함 | `vfs.rs` |  |
| 163 | acct | 없음 |  |  |
| 164 | settimeofday | 일부만 | `linux.rs` | 시간대는 안 봐요. 시간대만 주면 아무 일도 하지 않고 성공이라고 답해요. |
| 165 | mount | 일부만 | `linuxfs.rs` | tmpfs, ramfs, proc, sysfs, devtmpfs, myfs, bind, remount만 돼요. nosuid는 지켜요. noatime, tmpfs의 size=, 그 밖의 옵션과 proc·sysfs·devtmpfs의 ro는 받기만 해요. rbind는 맨 위 하나만 붙여요. MS_MOVE와 MS_SHARED는 EINVAL이에요. |
| 166 | umount2 | 일부만 | `linuxfs.rs` | MNT_EXPIRE와 UMOUNT_NOFOLLOW는 받기만 해요. MNT_FORCE는 MNT_DETACH와 같아요. |
| 167 | swapon | 없음 |  |  |
| 168 | swapoff | 없음 |  |  |
| 169 | reboot | 일부만 | `linux.rs` | 끄기와 다시 켜기만 해요. Ctrl+Alt+Del 켜기·끄기는 받기만 하고, 나머지는 EINVAL이에요. |
| 170 | sethostname | 답함 | `linuxfs.rs` |  |
| 171 | setdomainname | 답함 | `linuxfs.rs` |  |
| 172 | iopl | 없음 |  |  |
| 173 | ioperm | 없음 |  |  |
| 174 | create_module | 없음 |  |  |
| 175 | init_module | 없음 |  |  |
| 176 | delete_module | 없음 |  |  |
| 177 | get_kernel_syms | 없음 |  |  |
| 178 | query_module | 없음 |  |  |
| 179 | quotactl | 없음 |  |  |
| 180 | nfsservctl | 없음 |  |  |
| 181 | getpmsg | 없음 |  |  |
| 182 | putpmsg | 없음 |  |  |
| 183 | afs_syscall | 없음 |  |  |
| 184 | tuxcall | 없음 |  |  |
| 185 | security | 없음 |  |  |
| 186 | gettid | 답함 | `linux.rs` |  |
| 187 | readahead | 답함 | `fsmisc.rs` |  |
| 188 | setxattr | 일부만 | `xattr.rs` | user., trusted., security. 이름만 돼요. security.capability와 POSIX ACL(system.)은 EOPNOTSUPP예요. |
| 189 | lsetxattr | 일부만 | `xattr.rs` | user., trusted., security. 이름만 돼요. security.capability와 POSIX ACL(system.)은 EOPNOTSUPP예요. |
| 190 | fsetxattr | 일부만 | `xattr.rs` | user., trusted., security. 이름만 돼요. security.capability와 POSIX ACL(system.)은 EOPNOTSUPP예요. |
| 191 | getxattr | 답함 | `xattr.rs` | POSIX ACL(system.)은 EOPNOTSUPP예요. |
| 192 | lgetxattr | 답함 | `xattr.rs` | POSIX ACL(system.)은 EOPNOTSUPP예요. |
| 193 | fgetxattr | 답함 | `xattr.rs` | POSIX ACL(system.)은 EOPNOTSUPP예요. |
| 194 | listxattr | 답함 | `xattr.rs` |  |
| 195 | llistxattr | 답함 | `xattr.rs` |  |
| 196 | flistxattr | 답함 | `xattr.rs` |  |
| 197 | removexattr | 답함 | `xattr.rs` |  |
| 198 | lremovexattr | 답함 | `xattr.rs` |  |
| 199 | fremovexattr | 답함 | `xattr.rs` |  |
| 200 | tkill | 답함 | `linux.rs` |  |
| 201 | time | 답함 | `linux.rs` |  |
| 202 | futex | 일부만 | `linux.rs` | WAIT, WAKE, REQUEUE, CMP_REQUEUE, WAKE_OP, WAIT_BITSET, WAKE_BITSET만 돼요. 비트 집합은 가리지 않고 모두로 봐요. PI 잠금은 ENOSYS예요. |
| 203 | sched_setaffinity | 일부만 | `linuxext.rs` | 성공이라고 답하지만 CPU를 묶지 않아요. |
| 204 | sched_getaffinity | 일부만 | `linux.rs` | 늘 켜진 CPU 모두라고 답해요. pid는 안 봐요. |
| 205 | set_thread_area | 없음 |  |  |
| 206 | io_setup | 없음 |  |  |
| 207 | io_destroy | 없음 |  |  |
| 208 | io_getevents | 없음 |  |  |
| 209 | io_submit | 없음 |  |  |
| 210 | io_cancel | 없음 |  |  |
| 211 | get_thread_area | 없음 |  |  |
| 212 | lookup_dcookie | 없음 |  |  |
| 213 | epoll_create | 답함 | `linux.rs` |  |
| 214 | epoll_ctl_old | 없음 |  |  |
| 215 | epoll_wait_old | 없음 |  |  |
| 216 | remap_file_pages | 없음 |  |  |
| 217 | getdents64 | 답함 | `linuxfs.rs` |  |
| 218 | set_tid_address | 답함 | `linux.rs` |  |
| 219 | restart_syscall | 없음 |  |  |
| 220 | semtimedop | 일부만 | `linuxext.rs` | SEM_UNDO는 받기만 해요. 프로세스가 끝나도 되돌리지 않아요. |
| 221 | fadvise64 | 일부만 | `linux.rs` | 늘 성공이라고 답하고 아무 일도 하지 않아요. fd도 안 봐요. |
| 222 | timer_create | 일부만 | `ptimer.rs` | REALTIME, MONOTONIC, BOOTTIME과 내 CPU 시계만 돼요. _ALARM 시계는 EOPNOTSUPP, TAI는 EINVAL이에요. |
| 223 | timer_settime | 답함 | `ptimer.rs` |  |
| 224 | timer_gettime | 답함 | `ptimer.rs` |  |
| 225 | timer_getoverrun | 답함 | `ptimer.rs` |  |
| 226 | timer_delete | 답함 | `ptimer.rs` |  |
| 227 | clock_settime | 답함 | `linux.rs` |  |
| 228 | clock_gettime | 일부만 | `linux.rs` | TAI, _ALARM 시계, 다른 프로세스의 CPU 시계는 EINVAL이에요. |
| 229 | clock_getres | 일부만 | `linux.rs` | 늘 10 ms(커널 틱)라고 답해요. 시계 번호는 안 봐요. |
| 230 | clock_nanosleep | 일부만 | `linux.rs` | 시계 번호를 확인하지 않아요. TIMER_ABSTIME이면 REALTIME 말고는 모두(CPU 시계나 없는 번호도) 부팅 뒤 시간으로 봐요. |
| 231 | exit_group | 답함 | `scheduler.rs` |  |
| 232 | epoll_wait | 답함 | `epoll.rs` |  |
| 233 | epoll_ctl | 일부만 | `epoll.rs` | EPOLLEXCLUSIVE와 EPOLLWAKEUP은 받기만 해요. |
| 234 | tgkill | 답함 | `linux.rs` |  |
| 235 | utimes | 답함 | `linuxfs.rs` |  |
| 236 | vserver | 없음 |  |  |
| 237 | mbind | 없음 |  |  |
| 238 | set_mempolicy | 없음 |  |  |
| 239 | get_mempolicy | 없음 |  |  |
| 240 | mq_open | 답함 | `mqueue.rs` |  |
| 241 | mq_unlink | 답함 | `mqueue.rs` |  |
| 242 | mq_timedsend | 답함 | `mqueue.rs` |  |
| 243 | mq_timedreceive | 답함 | `mqueue.rs` |  |
| 244 | mq_notify | 일부만 | `mqueue.rs` | SIGEV_THREAD는 EINVAL이에요. |
| 245 | mq_getsetattr | 답함 | `mqueue.rs` |  |
| 246 | kexec_load | 없음 |  |  |
| 247 | waitid | 일부만 | `linuxext.rs` | __WNOTHREAD는 받기만 해요. 다섯째 인자 rusage는 채우지 않아요. |
| 248 | add_key | 없음 |  |  |
| 249 | request_key | 없음 |  |  |
| 250 | keyctl | 없음 |  |  |
| 251 | ioprio_set | 일부만 | `sysmisc.rs` | 값을 적어 두기만 해요. 디스크 순서는 바뀌지 않아요. |
| 252 | ioprio_get | 답함 | `sysmisc.rs` | 적어 둔 값을 돌려줘요. 디스크 순서는 그 값을 보지 않아요. |
| 253 | inotify_init | 답함 | `linuxext.rs` |  |
| 254 | inotify_add_watch | 일부만 | `linuxext.rs` | IN_EXCL_UNLINK는 받기만 해요. |
| 255 | inotify_rm_watch | 답함 | `linuxext.rs` |  |
| 256 | migrate_pages | 없음 |  |  |
| 257 | openat | 일부만 | `linuxfs.rs` | O_SYNC, O_DSYNC, O_DIRECT, O_ASYNC, O_NOATIME은 받기만 하고 지키지 않아요. O_TMPFILE은 EISDIR이에요. |
| 258 | mkdirat | 답함 | `linuxfs.rs` |  |
| 259 | mknodat | 일부만 | `linuxfs.rs` | 보통 파일과 FIFO만 만들어요. 장치와 소켓은 EPERM이에요. |
| 260 | fchownat | 답함 | `linuxfs.rs` |  |
| 261 | futimesat | 답함 | `linuxfs.rs` |  |
| 262 | newfstatat | 답함 | `linuxfs.rs` |  |
| 263 | unlinkat | 답함 | `linuxfs.rs` |  |
| 264 | renameat | 답함 | `linuxfs.rs` |  |
| 265 | linkat | 일부만 | `linuxfs.rs` | AT_EMPTY_PATH(열어 둔 파일에 이름 주기)는 ENOENT예요. |
| 266 | symlinkat | 답함 | `linuxfs.rs` |  |
| 267 | readlinkat | 답함 | `linuxfs.rs` |  |
| 268 | fchmodat | 답함 | `linuxfs.rs` |  |
| 269 | faccessat | 답함 | `linuxfs.rs` |  |
| 270 | pselect6 | 답함 | `linux.rs` |  |
| 271 | ppoll | 답함 | `linux.rs` |  |
| 272 | unshare | 일부만 | `ns.rs` | 마운트, UTS, IPC 이름 공간만 돼요. user, pid, net, cgroup, time은 EINVAL이에요. |
| 273 | set_robust_list | 답함 | `sysmisc.rs` |  |
| 274 | get_robust_list | 답함 | `sysmisc.rs` |  |
| 275 | splice | 답함 | `fsmisc.rs` | 페이지를 넘기지 않고 복사해요. |
| 276 | tee | 답함 | `fsmisc.rs` | 페이지를 넘기지 않고 복사해요. |
| 277 | sync_file_range | 답함 | `fsmisc.rs` | 쓰기는 시스템 호출이 끝날 때 이미 장치에 가 있어서 인자만 봐요. 장치의 쓰기 캐시는 fsync가 비워요. |
| 278 | vmsplice | 답함 | `fsmisc.rs` | 페이지를 넘기지 않고 복사해요. SPLICE_F_GIFT도요. |
| 279 | move_pages | 없음 |  |  |
| 280 | utimensat | 답함 | `linuxfs.rs` |  |
| 281 | epoll_pwait | 답함 | `epoll.rs` |  |
| 282 | signalfd | 답함 | `linuxext.rs` |  |
| 283 | timerfd_create | 답함 | `linuxext.rs` |  |
| 284 | eventfd | 답함 | `linux.rs` |  |
| 285 | fallocate | 일부만 | `fsmisc.rs` | 늘리기와 KEEP_SIZE만 해요(램디스크 파일 끝 뒤의 KEEP_SIZE는 EOPNOTSUPP). 구멍 내기, 당기기, 0으로 채우기는 EOPNOTSUPP예요. |
| 286 | timerfd_settime | 일부만 | `linuxext.rs` | TFD_TIMER_CANCEL_ON_SET은 받기만 해요. 시계를 바꿔도 ECANCELED가 오지 않아요. |
| 287 | timerfd_gettime | 답함 | `linuxext.rs` |  |
| 288 | accept4 | 답함 | `socket.rs` |  |
| 289 | signalfd4 | 답함 | `linuxext.rs` |  |
| 290 | eventfd2 | 답함 | `linux.rs` |  |
| 291 | epoll_create1 | 답함 | `epoll.rs` |  |
| 292 | dup3 | 답함 | `linux.rs` |  |
| 293 | pipe2 | 일부만 | `linux.rs` | O_CLOEXEC와 O_NONBLOCK만 지켜요. O_DIRECT(패킷 모드)는 받기만 해요. |
| 294 | inotify_init1 | 답함 | `linuxext.rs` |  |
| 295 | preadv | 답함 | `linuxext.rs` | 위치가 -1이면 EINVAL 대신 지금 위치를 써요. |
| 296 | pwritev | 답함 | `linuxext.rs` | 위치가 -1이면 EINVAL 대신 지금 위치를 써요. |
| 297 | rt_tgsigqueueinfo | 답함 | `ptimer.rs` |  |
| 298 | perf_event_open | 없음 |  |  |
| 299 | recvmmsg | 일부만 | `sysmisc.rs` | 한 통씩 recvmsg와 같아요. MSG_OOB는 인터넷 소켓이면 EINVAL이에요. AF_UNIX의 MSG_OOB와 MSG_ERRQUEUE는 몰라서 보통 데이터를 읽어요. 제어 메시지는 AF_UNIX의 것과 IPv6 홉 제한만 줘요. |
| 300 | fanotify_init | 없음 |  |  |
| 301 | fanotify_mark | 없음 |  |  |
| 302 | prlimit64 | 일부만 | `linux.rs` | CPU, FSIZE, DATA, NPROC, NOFILE, AS, MSGQUEUE만 지켜요. STACK, CORE, MEMLOCK 등은 적어 두기만 해요. NOFILE은 4096까지예요. |
| 303 | name_to_handle_at | 늘 거절 | `fsmisc.rs` | EOPNOTSUPP예요. 파일 손잡이를 만들지 않아요. |
| 304 | open_by_handle_at | 늘 거절 | `fsmisc.rs` | EOPNOTSUPP예요. 파일 손잡이를 만들지 않아요. |
| 305 | clock_adjtime | 일부만 | `linux.rs` | REALTIME만 돼요. ADJ_OFFSET은 조금씩이 아니라 한 번에 옮겨요. ADJ_FREQUENCY와 상태(PLL)는 적어 두기만 해요. ADJ_TICK은 EINVAL이에요. |
| 306 | syncfs | 일부만 | `vfs.rs` | fd를 보지 않고 늘 모든 디스크를 비워요. 없는 fd여도 성공이라고 답해요. |
| 307 | sendmmsg | 일부만 | `sysmisc.rs` | 한 통씩 sendmsg와 같아요. MSG_DONTWAIT와 MSG_NOSIGNAL만 봐요. MSG_OOB도 보통 데이터로 나가요. 인터넷 소켓의 제어 메시지(IP_PKTINFO 등)는 안 봐요. |
| 308 | setns | 일부만 | `ns.rs` | /proc/<pid>/ns의 마운트, UTS, IPC만 돼요. pidfd로 들어가기는 EINVAL이에요. |
| 309 | getcpu | 답함 | `linux.rs` |  |
| 310 | process_vm_readv | 답함 | `ptrace.rs` | 한 번에 16 MiB까지 옮겨요. |
| 311 | process_vm_writev | 답함 | `ptrace.rs` | 한 번에 16 MiB까지 옮겨요. |
| 312 | kcmp | 일부만 | `sysmisc.rs` | KCMP_EPOLL_TFD는 EOPNOTSUPP예요. |
| 313 | finit_module | 없음 |  |  |
| 314 | sched_setattr | 일부만 | `sysmisc.rs` | OTHER, BATCH, IDLE과 nice를 적어 두기만 해요. FIFO, RR, DEADLINE은 EPERM, RESET_ON_FORK와 UTIL_CLAMP는 EINVAL이에요. |
| 315 | sched_getattr | 답함 | `sysmisc.rs` |  |
| 316 | renameat2 | 일부만 | `linuxfs.rs` | RENAME_WHITEOUT은 EINVAL이에요. |
| 317 | seccomp | 일부만 | `seccomp.rs` | strict, filter, GET_ACTION_AVAIL만 돼요. 사용자 알림(NEW_LISTENER)은 EINVAL이에요. |
| 318 | getrandom | 답함 | `linux.rs` | 한 번에 64 KiB까지 줘요. 플래그는 안 봐요. |
| 319 | memfd_create | 일부만 | `linuxext.rs` | MFD_HUGETLB는 EINVAL이에요. |
| 320 | kexec_file_load | 없음 |  |  |
| 321 | bpf | 없음 |  |  |
| 322 | execveat | 일부만 | `linux.rs` | AT_SYMLINK_NOFOLLOW를 받기만 하고 링크를 따라가요. |
| 323 | userfaultfd | 없음 |  |  |
| 324 | membarrier | 일부만 | `sysmisc.rs` | RSEQ 명령과 CPU 하나만 고르기는 EINVAL이에요(QUERY도 없다고 답해요). |
| 325 | mlock2 | 일부만 | `linuxext.rs` | 스왑이 없어서 페이지가 쫓겨나지는 않아요. 하지만 주소를 확인하지 않고, 페이지를 미리 붙이지도 않아요. |
| 326 | copy_file_range | 답함 | `linuxext.rs` |  |
| 327 | preadv2 | 일부만 | `linuxext.rs` | RWF_NOWAIT와 RWF_HIPRI는 받기만 해요. |
| 328 | pwritev2 | 일부만 | `linuxext.rs` | RWF_NOWAIT와 RWF_HIPRI는 받기만 해요. RWF_APPEND는 성공이라고 답하지만 끝이 아니라 준 위치에 써요. RWF_DSYNC와 RWF_SYNC는 장치의 쓰기 캐시를 비우지 않아요. |
| 329 | pkey_mprotect | 일부만 | `linux.rs` | 키 -1만 돼요(mprotect와 같아요). 다른 키는 EINVAL이에요. |
| 330 | pkey_alloc | 늘 거절 | `sysmisc.rs` | ENOSPC예요(인자가 틀리면 EINVAL). CPU의 PKU 기능을 켜지 않아요. |
| 331 | pkey_free | 늘 거절 | `sysmisc.rs` | EINVAL이에요. CPU의 PKU 기능을 켜지 않아요. |
| 332 | statx | 일부만 | `linuxfs.rs` | 만든 시각(btime)과 마운트 번호는 주지 않아요(돌려주는 마스크에도 없다고 적어요). |
| 333 | io_pgetevents | 없음 |  |  |
| 334 | rseq | 없음 |  |  |
| 424 | pidfd_send_signal | 일부만 | `pidfd.rs` | 플래그는 0만 돼요. |
| 425 | io_uring_setup | 없음 |  |  |
| 426 | io_uring_enter | 없음 |  |  |
| 427 | io_uring_register | 없음 |  |  |
| 428 | open_tree | 없음 |  |  |
| 429 | move_mount | 없음 |  |  |
| 430 | fsopen | 없음 |  |  |
| 431 | fsconfig | 없음 |  |  |
| 432 | fsmount | 없음 |  |  |
| 433 | fspick | 없음 |  |  |
| 434 | pidfd_open | 일부만 | `pidfd.rs` | PIDFD_THREAD는 EINVAL이에요. |
| 435 | clone3 | 일부만 | `pidfd.rs` | clone과 같아요. set_tid는 EPERM, CLONE_INTO_CGROUP은 EINVAL이에요. |
| 436 | close_range | 일부만 | `linuxext.rs` | CLOSE_RANGE_UNSHARE는 받기만 해요. 표를 떼지 않고 닫아서 다른 스레드의 번호도 닫혀요. |
| 437 | openat2 | 일부만 | `fsmisc.rs` | O_TMPFILE은 EOPNOTSUPP, RESOLVE_CACHED는 EAGAIN이에요. 받기만 하는 플래그는 openat과 같아요. |
| 438 | pidfd_getfd | 답함 | `pidfd.rs` |  |
| 439 | faccessat2 | 답함 | `linuxfs.rs` |  |
| 440 | process_madvise | 없음 |  |  |
| 441 | epoll_pwait2 | 답함 | `sysmisc.rs` |  |
| 442 | mount_setattr | 없음 |  |  |
| 443 | quotactl_fd | 없음 |  |  |
| 444 | landlock_create_ruleset | 없음 |  |  |
| 445 | landlock_add_rule | 없음 |  |  |
| 446 | landlock_restrict_self | 없음 |  |  |
| 447 | memfd_secret | 없음 |  |  |
| 448 | process_mrelease | 없음 |  |  |
| 449 | futex_waitv | 없음 |  |  |
| 450 | set_mempolicy_home_node | 없음 |  |  |
| 451 | cachestat | 없음 |  |  |
| 452 | fchmodat2 | 답함 | `fsmisc.rs` |  |
| 453 | map_shadow_stack | 없음 |  |  |
| 454 | futex_wake | 없음 |  |  |
| 455 | futex_wait | 없음 |  |  |
| 456 | futex_requeue | 없음 |  |  |
| 457 | statmount | 없음 |  |  |
| 458 | listmount | 없음 |  |  |
| 459 | lsm_get_self_attr | 없음 |  |  |
| 460 | lsm_set_self_attr | 없음 |  |  |
| 461 | lsm_list_modules | 없음 |  |  |
| 462 | mseal | 없음 |  |  |
