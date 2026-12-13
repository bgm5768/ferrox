Welcome to my_os stage 4!

This file lives in a RAM disk. It was packed into the kernel at build
time (rootfs/README.txt) and unpacked into memory when the kernel booted.

Things to try:
  ls /bin            the user programs (each one is an ELF file)
  cat /docs/fs.txt   how the file system works
  echo hi > /tmp/a   write a file, then: cat /tmp/a
  hello & then hello two processes, same address, different memory
  ps                 every user process has its own page table
  bad kernel         a program that touches kernel memory gets killed

Everything you write is lost at reboot: there is no disk driver yet.
