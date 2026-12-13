Welcome to my_os stage 5!

This file lives in a RAM disk. It was packed into the kernel at build
time (rootfs/README.txt) and unpacked into memory when the kernel booted.
Files under / and /tmp live in RAM and are lost at reboot.

New in stage 5: a real disk. Everything under /disk is stored on the
second QEMU hard disk (disk.img) and survives a reboot.

Things to try:
  echo hi > /disk/note.txt   write a file on the disk
  df                         sizes of the RAM disk and of /disk
  shutdown                   sync the disk and power off
  (boot again)  cat /disk/note.txt   it is still there
  cp /bin/hello /disk/hello  then run it: /disk/hello
  cat /docs/fs.txt           how both file systems work
  cat /docs/syscalls.txt     the system call list
