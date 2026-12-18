[← 단계 목록](README.md) · [31단계 →](stage-31.md)

# 32단계: 디스크를 루트로, mount·umount

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 것 하나가 디스크 루트와 `mount`였어요. 지금까지 `/`는 늘 램디스크(initrd)라 에이전트가 깐 패키지와 고친 파일이 껐다 켜면 사라졌고, `mount`는 늘 `ENODEV`였어요. 이제 루트를 디스크 이미지로 켤 수 있고, root가 tmpfs·bind·remount·MyFS 디스크를 마운트해요.

```
$ MYOS_ROOT=disk cargo run -- microvm
...
root@ferrox:~# cat /proc/mounts
/dev/vda / myfs rw,relatime 0 0
proc /proc proc rw,relatime 0 0
devtmpfs /dev devtmpfs rw,relatime 0 0
tmpfs /run tmpfs rw,relatime 0 0
tmpfs /tmp tmpfs rw,relatime 0 0
/dev/vdb /disk myfs rw,relatime 0 0
```

## 32단계에서 한 것

### 디스크를 루트로 (`root=/dev/vda`)

- 커널 명령줄에 `root=/dev/vdX`(또는 `/dev/hdX`)가 있으면 initrd 없이 켜요. 그 디스크의 MyFS가 `/`가 되고, 그 위에 `/proc`, `/dev`, `/run`(tmpfs, `shm` 포함), `/tmp`(tmpfs)를 붙여요. `ro`를 더하면 읽기 전용이에요.
- 다음 디스크는 예전처럼 `/disk`에 붙어요.
- 실행기: `MYOS_ROOT=disk`면 `target/rootfs.img`(기본 256 MiB, `MYOS_ROOT_SIZE`)를 initrd 내용으로 만들어 첫 디스크로 붙이고 `root=/dev/vda`를 넘겨요. 이미지는 initrd 내용이 바뀔 때만 다시 만들어서(내용 해시를 `rootfs.img.src`에 적어 둬요) 그 안에 쓴 파일이 다음 부팅에도 남아요. `MYOS_ROOT_FRESH=1`은 새로 만들기, `MYOS_ROOT_RO=1`은 읽기 전용, `MYOS_ROOT=파일`은 그 이미지를 그대로 써요. microvm과 pvh에서 돼요.
- 이미지는 호스트에서 만들어요(`src/mkmyfs.rs`). initrd를 읽어 MyFS 버전 2 이미지를 쓰는데, 파일 데이터를 이어진 블록에 놓고 빈 곳은 건너뛰어(sparse) 써요.

### 디스크 이름과 장치 노드

- 디스크가 여러 개 붙어요(최대 8개). 이름은 리눅스와 같아요: virtio 디스크는 명령줄·PCI 순서대로 `vda`, `vdb`, …(주번호 254), IDE는 `hdb`, `hdc`.
- `/dev/vda` 같은 블록 장치 노드(`brw-rw---- root disk`)와 `/proc/partitions`, `/proc/devices`에 나와요. `/etc/group`에 `disk`(6) 그룹을 더했어요.
- 파일의 `st_dev`가 디스크마다 달라요(예전엔 디스크가 하나라 같았어요).

### `mount`, `umount2`

- 마운트 표를 커널에 두고 `/proc/mounts`, `/proc/self/mountinfo`(부모 id, 장치 번호, bind면 원래 디렉터리)를 거기서 만들어요. 겹쳐 마운트하면 맨 위 것이 보여요.
- `mount`(root만):
  - `tmpfs`·`ramfs`: `mode=`, `uid=`, `gid=` 옵션. 램에 새 디렉터리 트리를 만들어요.
  - `--bind`: 디렉터리를 다른 경로에서 다시 보여요.
  - `-o remount,ro|rw`: 디스크를 읽기 전용으로 바꾸거나 되돌려요. 읽기 전용이면 쓰기·만들기·속성 바꾸기가 `EROFS`.
  - MyFS(`-t myfs` 또는 자동): 블록 장치를 마운트해요. 이미 마운트된 디스크도 같은 ro/rw면 한 번 더 붙일 수 있어요.
  - `proc`, `devtmpfs`도 받아요. 모르는 종류는 `ENODEV`, 블록 장치가 아니면 `ENOTBLK`.
- `umount2`: `/`와 아래에 마운트가 있는 곳은 `EBUSY`(`MNT_DETACH`면 떼요), 마운트가 아닌 곳은 `EINVAL`. 디스크 마운트는 마지막으로 뗄 때 캐시를 쓰고 깨끗하다고 적어요. tmpfs는 떼면 내용이 사라져요.
- 마운트·언마운트는 30단계 감사 기록에 `mount`, `umount` 줄로 남아요.

### 블록 캐시와 미리 읽기

- MyFS 블록 캐시 크기가 1024블록(4 MiB)으로 고정이었는데, 마운트할 때 힙에 남은 자리의 1/4까지(최대 16384블록, 64 MiB) 늘려요. 가득 차면 오래된 1/16을 한 번에 비워요.
- 캐시에 없는 데이터 블록을 읽을 때 디스크에서 이어진 블록을 최대 32개(128 KiB) 한 번에 읽어 캐시에 넣어요. 루트가 디스크면 프로그램을 읽을 때 요청 수가 줄어요.
- `/proc/meminfo`의 `Buffers`가 모든 디스크 캐시의 합이에요.
- 리눅스 같은 파일 단위 페이지 캐시(디스크 파일 `mmap` 공유)는 아직이에요. 디스크 파일 `mmap`은 예전처럼 복사해요.

### 그 밖에

- `uname -r`은 `32.0-ferrox`, 상태 줄은 `Ferrox stage 32`예요. `man ferrox`에 DISKS AND MOUNTS 절, `/README.txt`에 32단계 설명을 더했어요.

## 32단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 마운트 표, 디스크 여러 개, `mount`·`umount` | `kernel/src/vfs.rs`, `kernel/src/linuxfs.rs`, `kernel/src/linux.rs` | `cat /proc/mounts` |
| 읽기 전용 마운트, 캐시 크기, 미리 읽기 | `kernel/src/diskfs.rs` | `mount -o remount,ro /disk` |
| tmpfs 트리 | `kernel/src/fs.rs` | `mount -t tmpfs x /mnt` |
| virtio-blk 여러 개 | `kernel/src/virtio_blk.rs`, `kernel/src/blockdev.rs` | `cat /proc/partitions` |
| `root=` 부팅 | `kernel/src/main.rs` | `cat /proc/cmdline` |
| `/proc/mountinfo`, `partitions`, `devices` | `kernel/src/procfs.rs` | `cat /proc/self/mountinfo` |
| 루트 이미지 만들기, `MYOS_ROOT` | `src/mkmyfs.rs`, `src/main.rs` | `MYOS_ROOT=disk cargo run -- microvm` |
| `disk` 그룹 | `rootfs/etc/group` | `ls -l /dev/vda` |
| 시험 | `tools/run_tests.py` (`stage32_main`, `stage32_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음). 루트 이미지는 256 MiB, 파일 606개, 실제로 쓴 크기 50,348 KiB이고 만드는 데 0.63~0.79초 걸렸어요.

`tools/boot_time.py`(microvm 5번, pvh 3번 평균), 같은 32단계 커널로 initrd와 디스크 루트를 비교했어요.

| | initrd 루트 | 디스크 루트 |
|---|---|---|
| microvm 로그인까지 | 0.735초 | 0.672초 |
| microvm 커널 시간 | 690.5 ms | 443.5 ms |
| pvh 로그인까지 | 0.930초 | 1.149초 |
| pvh 커널 시간 | 771.8 ms | 757.8 ms |
| 메모리 | 193.7 MiB | 193.8 MiB |

microvm은 49 MB initrd를 램 파일 시스템으로 옮기는 일이 없어져 커널 시간이 약 250 ms 줄었어요. pvh는 커널 시간은 비슷했지만 로그인까지는 0.22초 느렸어요. 원인은 아직 보지 않았어요.

VM 안에서(microvm) `python3 -c pass`:

| | 첫 번째 | 두 번째 |
|---|---|---|
| initrd 루트 | 0.34초 | 0.34초 |
| 디스크 루트(rw) | 0.67초 | 0.42초 |
| 디스크 루트(ro, 다시 켬) | 0.51초 | 0.45초 |

두 번째는 블록 캐시에 있어서 빨라지지만, 램디스크보다는 아직 느려요. 그때 `Buffers`는 25,192 kB였어요.

## 시험

시험 11개를 더해서 326개가 됐어요.

- tmpfs를 `mode=700,uid=1000`으로 마운트해 쓰고 `/proc/mounts`에 나오고, 떼면 빈 디렉터리예요.
- `/etc`를 bind 마운트하면 `mountinfo`에 원래 디렉터리 `/etc`가 나오고, 떼면 사라져요.
- `/disk`의 블록 장치를 다른 경로에 한 번 더 마운트해 같은 파일이 보이고, 뗀 뒤에도 `/disk`가 그대로 돼요.
- `remount,ro`면 `/disk`에 쓰기가 `Read-only file system`, `remount,rw`면 다시 돼요.
- `umount /`와 아래에 마운트가 있는 곳은 busy, 마운트가 아닌 디렉터리는 `Invalid argument`, 모르는 종류는 `No such device`.
- 일반 사용자는 `mount`·`umount`를 못 해요.
- `/proc/partitions`와 `/dev`에 블록 장치가 `brw-rw---- root disk`로 나와요.
- microvm `MYOS_ROOT=disk`: initrd 없이 `/dev/vda`가 `/`, `/dev/vdb`가 `/disk`, `/tmp`는 tmpfs이고 Python이 디스크에서 돌아요. `poweroff`로 꺼요.
- 다시 `MYOS_ROOT_RO=1`로 켜면 끄기 전에 쓴 파일이 있고, `/`는 쓰기를 거절하고 `/tmp`는 받아요.

전체 시험(한 번에 285개를 돌려요): bios 285/285, uefi 284/285, pvh 284/285. uefi 실패는 예전부터 TCG에서 가끔 실패하는 스케줄러 공평성(`csched`) 시험이에요. pvh 실패는 28단계 `df` 시험이 루트의 장치 번호를 `0:20`으로 기대해서였어요. 이제 마운트 표에서 실제 장치 번호(`0:1`)를 적어서 시험 기대값을 고쳤고, 고친 시험은 bios·uefi에서 통과했어요.

## 아직 안 되는 것

- 파일 단위 페이지 캐시가 없어서 디스크 파일 `mmap`은 복사예요. 디스크 루트에서 `python3 -c pass`가 캐시가 찬 뒤에도 램디스크보다 약 0.1초 느려요.
- ext4 같은 리눅스 파일 시스템, 파티션 표(MBR·GPT), 루프 장치(`mount -o loop`)는 안 돼요. MyFS 디스크 전체만 마운트해요.
- 마운트 전파(shared·slave), 마운트 네임스페이스, `pivot_root`는 없어요. 전파 플래그는 받기만 해요.
- MyFS에 저널이 없어서 갑자기 꺼지면 다음 부팅 때 고아 inode만 치워요.
- 진짜 Firecracker로 디스크 루트를 켜 보지는 못했어요(KVM이 없어요).
