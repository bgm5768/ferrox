Welcome to my_os stage 6!

This file lives in a RAM disk. It was packed into the kernel at build
time (rootfs/README.txt) and unpacked into memory when the kernel booted.
Files under / and /tmp live in RAM and are lost at reboot.

New in stage 5: a real disk. Everything under /disk is stored on the
second QEMU hard disk (disk.img) and survives a reboot.

New in stage 6: networking. An e1000 network card driver and our own
TCP/IP stack (Ethernet, ARP, IPv4, ICMP, UDP, DHCP, a small TCP client).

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
