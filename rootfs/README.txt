Welcome to Ferrox stage 45!

This file lives in a RAM disk. It was packed into an initrd file at build
time (rootfs/README.txt). The bootloader loaded that file into memory next
to the kernel, and the kernel unpacked it when it booted.
Files under / and /tmp live in RAM and are lost at reboot.

New in stage 5: a real disk. Everything under /disk is stored on the
second QEMU hard disk (disk.img) and survives a reboot.

New in stage 6: networking. An e1000 network card driver and our own
TCP/IP stack (Ethernet, ARP, IPv4, ICMP, UDP, DHCP, a small TCP client).

New in stage 7: UEFI boot. bootloader 0.11 starts us from UEFI (or BIOS)
and hands over a linear framebuffer. There is no text mode any more: the
kernel draws every letter itself with an 8x16 bitmap font (Spleen).

New in stage 9: a package manager. Programs like fortune, calc and motd
are not on the RAM disk. They come as packages from a small server on the
host (python3 tools/pkgtool.py serve repo) and are installed to /disk:
  pkg update                 fetch the package list from 10.0.2.2:8080
  pkg search                 list everything (pkg search WORD to filter)
  pkg install motd           installs motd and what it needs (4 packages)
  motd                       installed programs in /disk/bin run by name
  pkg list                   what is installed
  pkg remove motd            remove it (refused while another needs it)
  pkg upgrade                install newer versions
  pkg help                   all commands

New in stage 10: package signatures. pkg only accepts a package list
(INDEX + INDEX.sig) and package files (FILE.mpk + FILE.mpk.sig) that are
signed with an Ed25519 key this OS trusts. Trusted public keys are built
into the image (/etc/pkg/keys) or added by you (/disk/var/pkg/keys):
  pkg key list               the keys this OS trusts
  pkg key add FILE.pub       trust one more key (compare the id first!)
  pkg key remove ID          stop trusting a key you added
On the host: python3 tools/pkgtool.py keygen NAME makes a key pair.

New in stage 11: Linux programs. The kernel now also understands the Linux
x86_64 system call interface (the `syscall` instruction, Linux numbers), and
loads Linux ELF programs with a Linux-style start stack (argc, argv, envp,
auxv). So ordinary C programs written for Linux, compiled with musl libc and
-static, run here unchanged. These came from c/ in the source tree:
  chello a "b c"             printf and argv
  cinfo                      getenv, uname, time, errno
  cmem                       malloc (brk and mmap), qsort, a deep stack
  cfile /tmp                 stdio, stat, readdir, rename (try /disk too)
  cproc                      fork, pipe, dup2, execve, system, popen
  ccrash                     dies on a NULL pointer; the shell survives
  lua /home/hello.lua        the real Lua 5.4 interpreter, rebuilt
  lua                        interactive Lua (Ctrl+D or os.exit() to leave)

New in stage 12: signals and sockets for Linux programs. Programs can catch
signals with their own handlers (Ctrl+C sends SIGINT, SIGCHLD, SIGPIPE,
alarm), and use BSD sockets (TCP and UDP, listen/accept, poll, select).
  csignal                    16 signal checks
  csignal ctrlc              catches Ctrl+C three times
  cnettest                   52 socket checks over 127.0.0.1
  chttpget host 8000 /       fetch a page from the host (host = 10.0.2.2)
  ctcpserve                  TCP server; on the host: nc 127.0.0.1 5577
  cudpecho                   UDP echo; on the host: UDP to 127.0.0.1:5555
  busybox wget -O - http://10.0.2.2:8000/
  busybox httpd -f -p 80 -h /www   then open http://127.0.0.1:5580/ on the host
Not there yet: dynamic linking (.so files), threads, job control (Ctrl+Z),
a raw terminal, file permissions, shared memory, AF_UNIX, IPv6, epoll.

New in stage 14: several CPUs (SMP), epoll and a service manager. Threads
now run on 4 CPUs at once (csmp, csmp bench). At boot, svd starts the
servers listed in /etc/services and starts them again if they die; their
output goes to /var/log/NAME.log. Try: svc, svc log web, mem. Hardening:
W^X, ASLR, SMEP and UMIP (csecure).

New in stage 15: the big kernel lock is split. Pipes, sockets, epoll,
poll/select, timers and the scheduler now run on several CPUs at once with
their own locks. Try: lockstat (lock counts and order violations),
cstress quick (stress test on every CPU).

New in stage 16: every CPU has its own run queue. A woken task goes to an
idle CPU (or stays near the CPU that woke it), idle CPUs steal work from
busy ones, and switching tasks no longer takes the scheduler lock. Busy
kernel log lines are limited to 10 a second per kind. Try: csched,
csched bench, lockstat (the "sched:" lines at the end).
If the system ever seems stuck, press F12: every task and run queue is
printed on the serial port.

New in stage 17: the network stack no longer has one big lock. Every TCP
connection has its own lock, connections live in a 64-slot hash table,
listening sockets have their own accept queues, and ARP, loopback and the
card's send and receive rings are locked separately. A task waiting on a
socket is only woken when that socket has news. Try: cconn (hundreds of
connections from many threads on every CPU), lockstat (the "nic:" line),
cepoll serve 9000 4 (four epoll workers sharing one listening socket).

New in stage 18: virtio-net. The kernel drives QEMU's paravirtual network
card with several send/receive queue pairs and an MSI-X interrupt per
receive queue, so network work spreads over the CPUs. Try: fsh -c ifconfig
(card, queues, interrupts), lockstat rx.

New in stage 19: the usual Linux commands. You log in to ash (BusyBox's
shell) as root. It has history (Up arrow, history), Tab completion, line
editing, job control (Ctrl+Z, jobs, fg, bg), $PATH, quoting, pipes, 2>,
&&, || and scripts. /bin, /sbin, /usr/bin hold BusyBox's 400 commands:
  files    ls -al, cp -r, mv, rm -r, mkdir -p, ln -s, find, stat, du, df,
           chmod, chown, tar, gzip, md5sum, sha256sum, dd
  text     cat, less, more, head, tail -f, grep -E, sed, awk, cut, sort,
           uniq, tr, wc, diff, xargs, tee, vi
  system   ps, top, pstree, free, uptime, uname -a, kill, dmesg, mount,
           env, date, sleep, which, whoami, id, hostname, clear, history
  network  ping, ifconfig, ip, route, netstat, wget, nc, nslookup, arp
  users    su, adduser, passwd, id   (root and user; password: none)
  power    poweroff, reboot, shutdown -h now
The kernel now has a real terminal (termios: raw mode, Ctrl+C/Z, window
size), file owners and permission bits, symbolic and hard links, real
timestamps, /proc and /dev, and /disk files up to many megabytes.
The old Ferrox shell is still there as fsh (fsh -c "mem"), and its own
commands lockstat, mem, format, dhcp and lspci run from ash too.
Still missing: man pages, nano, real bash, IPv6, AF_UNIX sockets,
mounting new file systems, who/last (no login records).

New in stage 20: logging in, root, su, sudo, bash, nano and man.
Ferrox now starts with a login prompt. The accounts are
  root   password ferrox      (the administrator, home /root)
  user   password user        (in the wheel group, so it may use sudo)
Both log in to real GNU bash 5.3. Try:
  su -                       become root (asks for root's password)
  sudo id                    run one command as root (asks for YOUR password)
  sudo -l                    what you may run; rules are in /etc/sudoers
  visudo                     edit /etc/sudoers safely
  passwd                     change your password (SHA-512 in /etc/shadow)
  nano notes.txt             edit a file: Ctrl+O saves, Ctrl+X quits
  man bash                   read a manual page (q quits); man ferrox
  apropos editor             search the manual pages
  exit                       log out; the login prompt comes back
Underneath: set-user-ID programs (sudo and busybox are mode 4755), pseudo
terminals (/dev/ptmx, /dev/pts/N; sudo runs each command in one, so does
script), and AF_UNIX sockets (socketpair, named and abstract sockets,
passing open files, SO_PEERCRED; syslogd and logger use /dev/log).
The test programs cpty and cunix check them. Still missing: ssh (next),
dynamic linking, IPv6, mounting new file systems.

New in stage 21: ssh, scp, sftp, HTTPS and curl.
Ferrox runs an ssh server (dropbear 2026.95). QEMU forwards the host's
127.0.0.1:5522 to its port 22, so on your own PC (Linux, macOS, or the
OpenSSH client that comes with Windows 10 and 11) you can type
  ssh -p 5522 user@127.0.0.1           password user (root: ferrox)
  scp -P 5522 file.txt user@127.0.0.1:  copy a file in (sftp works too)
The host keys are made at the first boot and kept in /disk/etc/dropbear,
so they stay the same after a reboot. Put your public key in
~/.ssh/authorized_keys to log in without a password (~/.ssh is kept on
/disk/ssh). Inside Ferrox: ssh, scp and dropbearkey (the ssh client).
HTTPS: tlsd (mbedTLS 3.6) listens on port 443 and passes requests to the
www server; QEMU forwards https://127.0.0.1:5543/ to it. Its certificate
is self-signed (made at the first boot, /etc/ssl/ferrox.crt), so a
browser warns the first time. curl 8.23 checks certificates against the
Mozilla root list in /etc/ssl/certs/ca-certificates.crt. Try:
  curl --cacert /etc/ssl/ferrox.crt https://localhost/
  svc log ssh                login records; svc log https

New in stage 22: booting with no firmware (PVH).
A virtual machine manager such as QEMU (-kernel) or Firecracker can now
load the kernel and this RAM disk itself and jump straight into the
kernel, without BIOS, UEFI or a bootloader. On QEMU's small "microvm"
machine (no PCI, no ACPI) Ferrox reaches the login prompt in well under
a second even without hardware virtualization. The kernel prints how
long it took from its first instruction to the first program:
  dmesg | grep boot

New in stage 23: microVMs like Firecracker. With no PCI bus, network
cards come as virtio-mmio devices that the machine manager lists on the
kernel command line (cat /proc/cmdline). Without ACPI the CPUs come from
the MP table. The serial port is a console you can type on (there is no
keyboard), and these command line words are understood:
  ip=ADDR::GATEWAY:MASK::eth0:off[:DNS]   a fixed address (no DHCP)
  ferrox.time=SECONDS                     the time when there is no RTC
With no network card at all, 127.0.0.1 still works.

New in stage 24: virtio-blk disks. In a microVM (and with MYOS_BLK=virtio
on a PC) /disk lives on a virtio-blk disk, the only kind of disk
Firecracker gives. poweroff in a machine with no ACPI ends the VM the
Firecracker way (a CPU reset), after the disk is synced.

New in stage 25: machines with no PIT and no PIC, like Cloud Hypervisor.
When the old PC timer chip does not tick, Ferrox takes the CPU speed from
KVM, the CMOS clock or CPUID, runs the 100 Hz clock on the local APIC
timer, and takes device interrupts through the I/O APIC (dmesg | grep
ioapic). poweroff reads the ACPI FADT: on reduced-hardware ACPI (Cloud
Hypervisor) it writes the sleep control register.

New in stage 26: dynamic linking. A program built without -static asks
for the loader /lib/ld-musl-x86_64.so.1 (musl's libc.so). The kernel
loads that loader next to the program, and the loader finds the shared
libraries in /lib, maps them with mmap and links them. Try:
  cdynlib            uses /lib/libgreet.so
  cdlopen            loads libgreet.so at run time with dlopen
  ldd /bin/cdynlib   lists the shared libraries a program needs

New in stage 27: git and Python 3.12. Both are the real programs, not
rewrites. git keeps repositories on /disk like on Linux (no https clone
yet: there is no OpenSSL). Python has its standard library in
/usr/lib/python312.zip, with sqlite3, ctypes, asyncio and multiprocessing.
mmap(MAP_SHARED) is now real shared memory, so processes can share a lock
or a buffer (/dev/shm). Try:
  git init /disk/notes      start a repository
  python3                   the Python prompt (exit() to leave)
  python3 -m http.server    serve the current folder on port 8000

New in stage 28: GNU coreutils 9.7. ls, cp, sort, date, df, stat, timeout
and about ninety more are now the GNU programs (one file,
/usr/bin/coreutils, with a link for each name), so their options work
like on Linux. BusyBox is still the shell and the rest. eventfd(2) is new
for programs with an event loop. Try:
  ls --version               says GNU coreutils
  df -h                      disk space on / and /disk
  date -d 'next friday'      dates from words

New in stage 29: the clock follows the host. Boot with
ferrox.ntp=SERVER[:PORT] on the kernel command line and the time service
sets the clock once with sntp (to well under a second), then ntpd keeps it
there. Under KVM the kernel also reads the host time from kvmclock.
adjtimex(2) and clock_adjtime(2) are new. Try:
  sntp 10.0.2.2:123          how far off the clock is from an NTP server
                             on the host (sntp -s also sets the clock)
  adjtimex                   what the kernel clock reports
  svc log time               what the time service did

New in stage 30: the kernel keeps an audit log. Every program started,
every file opened for writing, created, removed, renamed or chmod-ed,
and every network connect, bind, listen and accept becomes one JSON line,
written by the kernel itself, so nothing in the VM (not even root) can
turn it off. root reads it in /proc/audit. If the VM has a second serial
port (COM2), every line also goes out of the VM as it happens. Try:
  tail -n 5 /proc/audit      the last five things that happened
  cat /proc/audit_status     how many lines, how many were dropped

New in stage 31: TLS for Python, git and pip. OpenSSL 3.5 is inside
python3, so ssl, https in urllib and the OpenSSL hashes (pbkdf2, scrypt)
work, and the openssl command makes keys and certificates. git clones
and fetches over https (git-remote-https, libcurl). pip 24.0 installs
pure Python wheels into /usr/lib/python3.12/site-packages (RAM disk, so
they are gone after a reboot; packages that need a C compiler do not
build here). All of them trust the Mozilla roots in /etc/ssl/cert.pem.
Try:
  python3 -c "import ssl; print(ssl.OPENSSL_VERSION)"
  openssl s_client -connect localhost:443 -CAfile /etc/ssl/ferrox.crt
  git clone https://github.com/bgm5768/ferrox   (needs the internet)
  pip install requests                           (needs the internet)

New in stage 32: the root file system can be a disk. Start with
MYOS_ROOT=disk (cargo run -- microvm): the runner writes target/rootfs.img
from the RAM disk contents, the kernel gets root=/dev/vda and no initrd,
and what you change in / is still there after a reboot (MYOS_ROOT_RO=1
makes / read-only; /tmp and /run are then RAM). mount and umount work for
root: tmpfs, bind mounts, remount,ro, and MyFS disks. Disks are named
vda, vdb, ... like Linux and show in /dev and /proc/partitions. Try:
  cat /proc/mounts                     what is mounted where
  mount -t tmpfs scratch /mnt          a RAM file system on /mnt
  mount --bind /etc /mnt               /etc seen again under /mnt
  mount -o remount,ro /disk            make /disk read-only
  umount /mnt

New in stage 33: running out of memory and resource limits. When memory
runs out the kernel kills the process using the most (like Linux's OOM
killer) and logs "Out of memory: Killed process ..." in dmesg and the audit
log, instead of the program crashing. /proc/<pid>/oom_score_adj (-1000 to
1000) moves a process up or down that list; -1000 protects it. setrlimit,
getrlimit and prlimit64 work, so ulimit does: -v (address space), -n (open
files), -f (file size, SIGXFSZ), -t (CPU seconds, SIGXCPU then SIGKILL),
-u (processes). /proc/<pid>/limits shows them. Try:
  ulimit -a                            all limits of this shell
  (ulimit -v 60000; python3 -c 'b=bytearray(10**8)')   MemoryError
  cat /proc/self/limits
  cat /proc/self/oom_score

New in stage 34: more Linux system calls for event loops, file watchers
and programs with several processes: timerfd, signalfd, inotify,
memfd_create, waitid, preadv/pwritev, copy_file_range, close_range, the
sched_* calls, and System V shared memory, semaphores and message queues
(/proc/sysvipc). Try:
  clinux                               67 checks of the new calls
  clinux inotify shm                   just some groups
  python3 -c 'import os; print(os.memfd_create("x"))'
  ipcs                                 System V IPC objects

New in stage 35: IPv6. eth0 gets a link-local fe80:: address and a global
address from the router's advertisement (QEMU: fec0::/64), neighbor
discovery finds MAC addresses, and TCP and UDP work over AF_INET6 sockets.
A socket on :: also accepts IPv4 clients (as ::ffff:a.b.c.d) unless
IPV6_V6ONLY is set. ipv6=ADDR/LEN[,GATEWAY] on the kernel command line fixes
the address. Try:
  ip -6 addr; ip -6 route              addresses and routes
  ping6 -c 3 fec0::2                   ping the QEMU router (= the host)
  ping6 -c 3 ::1                       loopback
  cat /proc/net/if_inet6 /proc/net/tcp6

New in stage 36: /sys and /dev/rtc0. /sys shows the CPUs, network cards,
disks and clock chip as files, like on Linux, and /dev/rtc0 lets root read
and set the clock chip with hwclock (the chip keeps UTC, see /etc/adjtime).
Try:
  cat /sys/devices/system/cpu/online   CPUs that are on (0-3)
  ls /sys/class/net; cat /sys/class/net/eth0/address
  cat /sys/block/vda/size              disk size in 512-byte sectors
  hwclock -r                           read the clock chip
  hwclock -w -u                        copy the system time to the chip

New in stage 37: Korean (and Japanese, Chinese, Greek, Russian, symbols)
on the screen. The console reads UTF-8 and draws everything outside ASCII
with GNU Unifont; Hangul and CJK take two columns, counted like musl's
wcwidth, so bash and the other programs keep the cursor in the right place.
Broken bytes show U+FFFD. Typing Korean on the keyboard is not there yet,
and BusyBox vi does not know UTF-8: edit Korean files with nano.
Try:
  cat /usr/share/ferrox/hello-unicode.txt
  printf '\355\225\234\352\270\200\n'     prints the two syllables 'hangeul'
  touch "$(printf '\355\225\234').txt"; ls -l   Korean file names
  cat /proc/console                    the text on the screen (root only)

New in stage 38: per-process permissions (policies). A policy says which
paths a job may read, write and run programs from, and where it may
connect; the kernel enforces it for the process and all its children, and
nobody can take it off again, not even root. Anything not allowed fails
with "Permission denied" and shows up in /proc/audit as a "deny" line.
Inside a policy sudo and su cannot make root, mount and clock changes are
refused, and signals only reach the same session. The web, www and https
services now run as the user www-data, each inside its own policy
(/etc/ferrox/policy). Try:
  sandbox -f agent -- bash             an agent job: git and python3 work,
                                       only /tmp is writable
  sandbox -r /etc -x /bin -x /lib -w /tmp -- sh
  echo hi > /etc/x                     (inside) Permission denied
  sandbox -s                           show the policy of this shell
  grep '"deny"' /proc/audit            what was refused, and by which policy
  sandbox -t /etc/ferrox/policy/agent.policy   check a policy file
  ps -o user,args                      web, www and https run as www-data

New in stage 39: two editions. `cat /etc/ferrox/edition` says which one
you booted. The full edition has everything in this file. The core edition
keeps only BusyBox, the Ferrox tools (pkg, svd, svc, sandbox, sntp, cepoll,
fsh, http) and the musl loader: its initrd is about 2.5 MB instead of 48 MB,
the login shell is ash, and ls, sort and date are BusyBox again. On the core
edition the big programs are signed packages that install to /disk. On the
host: python3 tools/pkgtool.py ports && python3 tools/pkgtool.py serve repo-ports
  pkg update                           the 9 packages of the ports repository
  pkg install python                   Python 3.12 and pip (pulls in ca-certs)
  pkg install git curl openssl bash nano lua pigz
  python3 -c 'import sys; print(sys.prefix)'   /disk
The test programs (chello, cinfo, cthread, csched, forktest, hello, ...) are
no longer in either edition. They are only in the test image that
tools/run_tests.py builds (MYOS_TEST_IMAGE=1).

New in stage 40: memory. The kernel heap grows only as needed and the files
of this RAM disk are read in place (copied only when you change one), so
Ferrox uses about 5.5 MB when the first program starts and boots in 48 MB
(core image) or 128 MB (full image). Changed files on the RAM disk may use up
to half the RAM; after that writes fail with "No space left on device".
Try:
  free -k                              memory in KiB
  dd if=/dev/zero of=/tmp/big bs=1M count=400; rm /tmp/big; free -k

New in stage 41: syslog, cron and time zones. At boot svd starts syslogd
(writes /var/log/messages), klogd (copies new kernel log lines into it) and
crond (runs the crontabs in /var/spool/cron/crontabs). The full edition has
the IANA time zone database in /usr/share/zoneinfo; /etc/localtime is UTC,
and ferrox.tz=Asia/Seoul on the kernel command line picks another zone at
boot. Try:
  logger hello; tail -n 3 /var/log/messages
  crontab -e                           edit root's crontab (crontab -l shows it)
  TZ=Asia/Seoul date; TZ=America/New_York date
  python3 -c 'import zoneinfo; print(zoneinfo.ZoneInfo("Europe/Paris"))'

New in stage 42: release files. The kernel can unpack an xz-compressed initrd
by itself, the release kernel is 1.50 MB (only Hangul and Latin glyphs are
inside; the full edition loads the complete font from
/usr/share/consolefonts/unifont.bin at boot), and on the host
python3 tools/mkdist.py writes the microVM files (kernel + initrd.xz, 2.57 MB
for the core edition) and ISOs that boot with BIOS and UEFI (core 3.61 MB).
Try:
  dmesg | grep -E 'unpacked xz|Console font'
  printf '\352\260\200 \344\270\200\n'   a Hangul syllable and a kanji; on the core
                                       edition the kanji shows as U+FFFD

New in stages 43 to 45. 43: chroot(2) and flock(2) are real now. Inside a new
root ".." stops at "/", links and /proc entries that lead outside are refused,
and mount and the sandbox policy are not available. 44: booting is faster; the
login prompt no longer waits for DHCP, and a program that uses the network
before the address arrives waits for it by itself. 45: python3, openssl, curl
and git share one copy of OpenSSL, libcurl and zlib in /usr/lib (package "libs"
on the core edition), and programs that map the same file share its memory.
Try:
  mkdir -p /tmp/r/bin && cp /bin/busybox /tmp/r/bin/sh
  chroot /tmp/r /bin/sh -c 'cd ../..; pwd; echo /*'
  flock /tmp/lock sleep 5 & flock -n /tmp/lock echo hi || echo busy
  ldd /usr/bin/curl; grep -E 'Mapped|SReclaimable' /proc/meminfo

New in stage 46: kernel log lines between your typing? As root, dmesg -n 1
keeps them off the console (dmesg still shows them; dmesg -n 7 brings them
back). Anyone can look at services, but only root can change them. An agent
job (sandbox -f agent) reads only the ordinary settings in /etc. Try:
  svc help                             all service commands
  sudo svc restart web                 change a service (password: user)
  getent services ssh; getent passwd user; getent hosts ferrox
  python3 -m venv /tmp/v; . /tmp/v/bin/activate; pip list

Network things to try:
  ifconfig                   address and packet counters (ip addr also works)
  ping -c 3 10.0.2.2         ping the QEMU gateway (= the host)
  route -n                   the routing table (ip route also works)
  netstat -tln               listening TCP ports
  wget -O - http://10.0.2.2:8000/   needs a web server on the host
  lspci                      PCI devices

Disk things to try:
  echo hi > /disk/note.txt   write a file on the disk
  df -h                      sizes of the RAM disk and of /disk
  poweroff                   sync the disk and power off
  (boot again)  cat /disk/note.txt   it is still there
  cp /bin/svc /disk/svc      then run it: /disk/svc
  cat /docs/fs.txt           how both file systems work
  cat /docs/syscalls.txt     the system call list
