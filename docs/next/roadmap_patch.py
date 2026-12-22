import json, sys
n = json.load(open(sys.argv[1]))
import os
p = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "ROADMAP.md")
t = open(p, encoding="utf-8").read()

def sub(old, new):
    global t
    if old not in t:
        raise SystemExit("not found: " + old[:60])
    t = t.replace(old, new, 1)

sub("지금은 **38단계**까지 왔어요. 커널은 약 39,400줄, 리눅스 시스템 호출은 약 229개이고, 자동 테스트 395개가 BIOS·UEFI·PVH·microvm에서 돌아요.",
    "지금은 **39단계**까지 왔어요. 커널은 약 39,500줄, 리눅스 시스템 호출은 약 229개이고, 자동 테스트 %d개가 BIOS·UEFI·PVH·microvm에서 돌아요. "
    "이미지는 39단계부터 두 가지예요. 핵심판(BusyBox와 Ferrox 도구, 램디스크 %s MB)과 전체판(Python, git, OpenSSL ...)이에요." % (n["tests_total"], n["core_raw"]))
sub("네 묶음으로 나눠요. 앞 묶음이 끝나야 뒤 묶음이 쓸모 있어요.",
    "다섯 묶음으로 나눠요. 앞 묶음이 끝나야 뒤 묶음이 쓸모 있어요. E(더 작고 빠르게)는 39단계부터 A~D와 나란히 해요.")
E = """
### E. 더 작고 빠르게 (Tiny Core보다)

에이전트 샌드박스는 VM을 아주 많이, 아주 자주 켜요. 그래서 받는 크기, VM 하나의 메모리, 켜지는 시간이 곧 비용이에요. 비교 대상은 가장 작은 리눅스 배포판으로 꼽히는 Tiny Core 17.0이에요(Core ISO 19.5 MiB, CorePure64 ISO 24.7 MiB, 최소 메모리 28~46 MB). "리눅스 상위호환"은 "Tiny Core에서 도는 리눅스 프로그램은 Ferrox에서도 고치지 않고 돌고, 그 위에 리눅스에 없는 정책·감사·서명 실행이 있다"로 잡고 숫자로 재요.

**39단계에서 1번을 했어요.** 이미지가 핵심판과 전체판 두 가지예요. 핵심판은 BusyBox, Ferrox 도구, musl 로더만 담아 램디스크가 %(core_raw)s MB이고, 커널과 함께 압축하면 %(core_dl)s MB예요(Core ISO의 약 %(core_ratio)s분의 1). 전체판은 압축하면 %(full_dl)s MB로 CorePure64보다 작아요. 핵심판에서는 Python·git·curl·OpenSSL·bash·nano·Lua·pigz를 서명된 패키지(`ports/`, `pkgtool.py ports`)로 `/disk`에 깔아요. 시험 프로그램은 시험판에만 들어가고, `tools/size_report.py`가 단계마다 크기를 재요. 덤으로 IDE 디스크에서 큰 파일을 다시 켠 뒤 읽지 못하던 32단계 버그를 고쳤어요([39단계 기록](stages/stage-39.md)).

| 단계 | 할 일 | 끝났다고 보는 숫자 |
|---|---|---|
| **39** | 크기 재는 도구, 핵심판·전체판, 큰 프로그램은 서명된 패키지로, 시험 프로그램은 시험판에만, 핵심판 로그인 셸은 ash | **했어요**: 핵심판 램디스크 %(core_raw)s MB(목표 2.6 MB 이하), 두 이미지 모두 자동 시험 |
| 40 | 메모리: 힙을 필요할 때 늘리기, 램디스크를 복사하지 않고 제자리에서 쓰기 | 핵심판 48 MB, 전체판 128 MB 메모리에서 켜짐, 부팅 0.25초 이상 단축 |
| 41 | 압축한 램디스크(zstd 또는 xz), release 커널 기본, 커널 크기 줄이기, 한글·라틴만 남긴 글꼴, microVM용 두 파일(커널, 램디스크)과 PC용 ISO | 핵심판 받는 크기 3 MB 이하 |
| 42 | 빠른 부팅: 부팅 때 자가 시험 끄기, DHCP를 뒤에서, 타이머 재기 줄이기, 시리얼 메시지 줄이기 | KVM 없는 microvm 로그인 0.4초 이하 |
| 43 | 중복 없애기: OpenSSL 하나로, git 파일 합치기, Python 표준 라이브러리와 pip를 따로, 파일 페이지 캐시 나눠 쓰기 | 전체판 램디스크 30 MB 이하, 압축 16 MB 이하 |
| 44 | 호환 재기: 시스템 호출 표 자동으로, LTP `syscalls` 일부, 배포판 프로그램 50개 묶음 | 숫자를 README에 공개, LTP 고른 시험 70%% |
| 45 | Tiny Core 그대로 켜기: 리눅스 부트 방식, cpio initramfs, `devtmpfs`, Tiny Core 시작 스크립트가 묻는 `/proc`·`/sys` | Tiny Core `rootfs64.gz`로 그 셸까지 켜짐 |
| 46 | 모자란 호환 채우기: 확장 속성, POSIX 타이머, `pidfd`, `clone3`, `ptrace`(strace), `seccomp`, 네임스페이스 기초 | 시스템 호출 260개 이상, strace 동작 |
| 47 | KVM이 있는 PC에서 Tiny Core와 나란히 재기: 크기, 메모리, 로그인까지 시간 | 셋 모두 Tiny Core보다 앞선 표, 커널 안 시간 125 ms 이하 |
""" % n
anchor = "\n---\n\n## 3. 뒤로 미룬 것"
sub(anchor, E + anchor)
row = "| 패키지와 업데이트 | 보안 수정 받기 | **[9][10][일부]** 서명된 패키지. 커널 업데이트는 앞으로 |"
sub(row, row + "\n| 이미지 크기 | VM을 많이 켤 때의 비용 | **[39]** 핵심판(램디스크 %(core_raw)s MB, 커널과 압축 %(core_dl)s MB)과 전체판(압축 %(full_dl)s MB), 핵심판용 큰 프로그램 패키지 9개, `tools/size_report.py`. 메모리 줄이기(40), 압축 배포 파일(41)은 앞으로 |" % n)
open(p, "w", encoding="utf-8").write(t)
print("roadmap patched")
