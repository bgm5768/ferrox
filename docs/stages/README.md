# 단계별 기록 · Stage notes

[← Ferrox README](../../README.ko.md) · [English README](../../README.md)

Ferrox를 만들면서 단계마다 남긴 설명이에요. 무엇을 왜 바꿨는지, 잰 숫자, 그때의 한계와 다음 계획이 들어 있어요. 앞 단계의 설명은 그 단계 때 쓴 그대로라서, 파일 경로나 명령이 지금과 조금 다를 수 있어요.

> These are the original per-stage notes, written in Korean while building Ferrox. Each stage is also one commit; the commit links in the [main README](../../README.md#built-in-42-stages) show the full source at that point.

| 단계 | 설명 | 커밋 |
|---|---|---|
| 55 | [전원이 나가도 안 깨지는 파일(저널), 껐다 켜도 남는 되돌리기](stage-55.md) | [`314bc92`](https://github.com/bgm5768/ferrox/tree/314bc9204476e076c52c29cf418b79ff0233d550) |
| 54 | [디스크 쓰기 빠르게(모아서 쓰기, IDE DMA, 쓰는 동안에도 다른 프로그램이 돌기)](stage-54.md) | [`8069cab`](https://github.com/bgm5768/ferrox/tree/8069cabde5d1ef1dcf4b1b4f9c2ed06f149de859) |
| 53 | [호스트에서 vsock으로 VM 다루기(파이썬 SDK, `ferrox` 명령)](stage-53.md) | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) |
| 52 | [비밀키는 호스트의 프록시에, VM에는 대역 토큰만](stage-52.md) | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) |
| 51 | [서명된 프로그램만 실행](stage-51.md) | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) |
| 50 | [명령 단위 되돌리기(`undo`)](stage-50.md) | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) |
| 48 | [리눅스 기능 더하기(seccomp, 이름 공간, ptrace, POSIX 타이머, 확장 속성)](stage-48.md) | [`33cf209`](https://github.com/bgm5768/ferrox/tree/33cf209c3538b8cb17d972966856eacb75ad814c) |
| 46 | [리눅스 호환 재기(프로그램 50개, 시스템 호출 표)](stage-46.md) | [`4d8fddd`](https://github.com/bgm5768/ferrox/tree/4d8fdddd05c61eec617fb65aa951ea1cab9fc9d7) |
| 45 | [중복 없애기(공유 OpenSSL·libcurl·zlib, 라이브러리 페이지 나눠 쓰기)](stage-45.md) | [`ea0c7ea`](https://github.com/bgm5768/ferrox/tree/ea0c7ea65680e6010bcb32ca22568202a06d5fed) |
| 44 | [빠른 부팅(자가 시험·타이머 재기·DHCP 기다리기 줄이기, xz 풀기 빠르게)](stage-44.md) | [`970010b`](https://github.com/bgm5768/ferrox/tree/970010b5a2ea53d317f17620cb8ac727689f4fc3) |
| 43 | [chroot·flock, 알파인 apk가 쓰는 시스템 호출](stage-43.md) | [`d6440d7`](https://github.com/bgm5768/ferrox/tree/d6440d7769a9366a9b17e29abc2e92158d16a97d) |
| 42 | [압축한 램디스크(xz), release 커널, 한글·라틴 글꼴, PC용 ISO](stage-42.md) | [`eced62f`](https://github.com/bgm5768/ferrox/tree/eced62fbed980110bbc297a1f66f705892fe5003) |
| 41 | [syslogd·crond 부팅 때, 시간대 자료(zoneinfo)](stage-41.md) | [`7b7c324`](https://github.com/bgm5768/ferrox/tree/7b7c3241c2fb3bbddd2955c37ed9f2adced2f7ed) |
| 40 | [메모리: 필요할 때 느는 힙, 제자리 램디스크](stage-40.md) | [`cba54eb`](https://github.com/bgm5768/ferrox/tree/cba54eb593b0d0e395efc271d9e45b9eea365bac) |
| 39 | [핵심판·전체판 두 가지 이미지](stage-39.md) | [`69d7496`](https://github.com/bgm5768/ferrox/tree/69d749688b0fb99a848c42859df137b00fce841c) |
| 38 | [프로세스별 권한(정책 파일과 www-data 서비스)](stage-38.md) | [`4dd65a9`](https://github.com/bgm5768/ferrox/tree/4dd65a916140f488dc901e20b36a45589a8c79ae) |
| 37 | [한글 화면(UTF-8 콘솔과 Unifont)](stage-37.md) | [`83741c3`](https://github.com/bgm5768/ferrox/tree/83741c320a47a412172ccaecf31dd31f5a675afb) |
| 36 | [/sys와 /dev/rtc(CPU·네트워크·디스크·시계 칩, hwclock)](stage-36.md) | [`b963c93`](https://github.com/bgm5768/ferrox/tree/b963c93856ae92bfd8165abd4bca0a62aa06f4b9) |
| 35 | [IPv6(링크 로컬·SLAAC, 이웃 찾기, ping6, AF_INET6)](stage-35.md) | [`0fc908c`](https://github.com/bgm5768/ferrox/tree/0fc908cc3155ad3992847b8e6b586f7b0e7e364b) |
| 34 | [리눅스 시스템 호출 묶음(timerfd·signalfd·inotify·memfd·SysV IPC)](stage-34.md) | [`3e58f09`](https://github.com/bgm5768/ferrox/tree/3e58f09147cfac4c021902d58e770bdaffa8324b) |
| 33 | [메모리가 모자랄 때(OOM)와 자원 한도](stage-33.md) | [`d1e89ef`](https://github.com/bgm5768/ferrox/tree/d1e89ef94dbbd2872c935e0c040cd4474efa6f7a) |
| 32 | [디스크를 루트로, mount·umount](stage-32.md) | [`c1f005a`](https://github.com/bgm5768/ferrox/tree/c1f005a0bfce84ae7da7ea6c153b6c658f00b470) |
| 31 | [Python·git·pip에 TLS](stage-31.md) | [`79795b3`](https://github.com/bgm5768/ferrox/tree/79795b3a83e1c22f5d3886651544615aee4c2dd0) |
| 30 | [커널이 남기는 기록(JSON)](stage-30.md) | [`cf9f88e`](https://github.com/bgm5768/ferrox/tree/cf9f88e0d489f35e4cd6dc7eff44cbe982c7af56) |
| 29 | [호스트 시계에 맞추기](stage-29.md) | [`256b398`](https://github.com/bgm5768/ferrox/tree/256b398488e1af67c91516765bd1d1241c11dc35) |
| 28 | [GNU coreutils와 eventfd](stage-28.md) | [`163d197`](https://github.com/bgm5768/ferrox/tree/163d1978f10295b5a46ceb67fc293d33eee12e0d) |
| 27 | [git과 Python, 진짜 공유 메모리](stage-27.md) | [`f8ce86a`](https://github.com/bgm5768/ferrox/tree/f8ce86a1a40a43d4b6ae4bcf88b86eafa7d81f50) |
| 26 | [동적 링크(musl 로더, 공유 라이브러리)](stage-26.md) | [`f987b64`](https://github.com/bgm5768/ferrox/tree/f987b641cda7d357606e657b85c704a68a30907d) |
| 25 | [PIT·PIC 없는 기계(Cloud Hypervisor)에서 켜기](stage-25.md) | [`dc16751`](https://github.com/bgm5768/ferrox/tree/dc16751e47efbee3bb86886ffba03d6e081db527) |
| 24 | [virtio-blk 디스크](stage-24.md) | [`e545181`](https://github.com/bgm5768/ferrox/tree/e5451818a6423678dfa91ac236328a3f838a3a60) |
| 23 | [Firecracker 같은 microVM에서 켜기 준비](stage-23.md) | [`e284cbd`](https://github.com/bgm5768/ferrox/tree/e284cbd8488f97930baa220a0d5b01e6ab3e52a8) |
| 22 | [펌웨어 없이 켜기(PVH)와 부팅 시간 재기](stage-22.md) | [`93e5368`](https://github.com/bgm5768/ferrox/tree/93e53687557288d0bbe00f8512d0738841f7ae65) |
| 21 | [ssh, scp, sftp, HTTPS, curl](stage-21.md) | [`a408edf`](https://github.com/bgm5768/ferrox/tree/a408edf2c2fc985c410b686e8852ad02d93f3063) |
| 20 | [로그인, root, su, sudo, bash, nano, man](stage-20.md) | [`8a60121`](https://github.com/bgm5768/ferrox/tree/8a60121784d324b3f3427e9dc6722949d39e76fa) |
| 19 | [리눅스 기본 명령어 전부](stage-19.md) | [`e1177a9`](https://github.com/bgm5768/ferrox/tree/e1177a91da892aaabf7a9913ff4a3ea95ab20040) |
| 18 | [virtio-net과 패킷 나누기](stage-18.md) | [`c77b666`](https://github.com/bgm5768/ferrox/tree/c77b666b0cb5306f0280e5cfa645bcd036961ad4) |
| 17 | [연결별 네트워크 락](stage-17.md) | [`c2ecdf0`](https://github.com/bgm5768/ferrox/tree/c2ecdf0f7ceb4a655740663985f9fa870427162d) |
| 16 | [CPU별 실행 대기열](stage-16.md) | [`2d021b3`](https://github.com/bgm5768/ferrox/tree/2d021b37544637f55aabef173c2f6f654246ccb7) |
| 15 | [커널 잠금 쪼개기](stage-15.md) | [`f45ea6b`](https://github.com/bgm5768/ferrox/tree/f45ea6b2d68c94a5e8460051ba19fb20a4fd06df) |
| 14 | [CPU 여러 개와 실서버 준비](stage-14.md) | [`11608ce`](https://github.com/bgm5768/ferrox/tree/11608ce52ff121c38f792fd460e8de0c71e6ca95) |
| 13 | [스레드](stage-13.md) | [`c1382a5`](https://github.com/bgm5768/ferrox/tree/c1382a57e47302894f0c5acf48279a25f080b9d1) |
| 12 | [시그널과 소켓](stage-12.md) | [`e174eae`](https://github.com/bgm5768/ferrox/tree/e174eae3d2f12f6987f8f91498b54a621194f7f9) |
| 11 | [리눅스 프로그램 호환](stage-11.md) | [`9005af3`](https://github.com/bgm5768/ferrox/tree/9005af3309fccfa972224e652f5e1253163188cd) |
| 10 | [패키지 서명](stage-10.md) | [`cc09763`](https://github.com/bgm5768/ferrox/tree/cc09763394d30778dd6aa032f59514e403d22f7e) |
| 9 | [패키지 관리자](stage-09.md) | [`b37b418`](https://github.com/bgm5768/ferrox/tree/b37b418ea939a323bc69e08371bfddbf034b3753) |
| 8 | [fork, exec, 파이프](stage-08.md) | [`303f87f`](https://github.com/bgm5768/ferrox/tree/303f87f284436d87c69fa9c924e19728b129ffec) |
| 7 | [UEFI와 프레임버퍼](stage-07.md) (PC에 USB로 켜기, 준비물 포함) | [`16ab210`](https://github.com/bgm5768/ferrox/tree/16ab210750a3b74ccb72f7e4f8543f0b419cfb4b) |
| 6 | [네트워크 (e1000과 TCP/IP)](stage-06.md) | [`e762793`](https://github.com/bgm5768/ferrox/tree/e762793de77b2fa6e7921220711d2f86f460ef72) |
| 5 | [디스크와 MyFS](stage-05.md) | [`839c57c`](https://github.com/bgm5768/ferrox/tree/839c57ca58895814082c97db28c5680f254f67b3) |
| 4 | [사용자 모드, 시스템 호출, ELF](stage-04.md) | [`ec841c9`](https://github.com/bgm5768/ferrox/tree/ec841c9be1a510ac6d7e22cf729fdaf36c3dd932) |
| 1~3 | 커밋 안의 README를 보세요 | [`070d605`](https://github.com/bgm5768/ferrox/tree/070d605558494e8026294f48614b875746fe04f0) · [`ad24319`](https://github.com/bgm5768/ferrox/tree/ad243192b1acb8302afa461e4d3301961add2bc2) · [`46e374c`](https://github.com/bgm5768/ferrox/tree/46e374c7aba17f96ce01c13cff709d043c6a2a75) |

함께 읽기: [락 설계](../LOCKING.md) · [로드맵](../ROADMAP.md)
