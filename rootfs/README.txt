Welcome to my_os stage 11!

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
Not there yet: dynamic linking (.so files), threads, signal handlers,
file permissions, shared memory, sockets for Linux programs.

Network things to try:
  ifconfig                   address, gateway, packet counters
  ping 10.0.2.2              ping the QEMU gateway (= the host)
  arp                        IP -> MAC cache
  udpecho &                  then on the host: send UDP to 127.0.0.1:5555
  http 10.0.2.2 8000 /       needs a web server on the host, port 8000
  lspci                      PCI devices

Disk things to try:
  echo hi > /disk/note.txt   write a file on the disk
  df                         sizes of the RAM disk and of /disk
  shutdown                   sync the disk and power off
  (boot again)  cat /disk/note.txt   it is still there
  cp /bin/hello /disk/hello  then run it: /disk/hello
  cat /docs/fs.txt           how both file systems work
  cat /docs/syscalls.txt     the system call list
