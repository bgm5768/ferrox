# busybox (12단계, 19단계부터 기본 명령)

[BusyBox](https://busybox.net) 1.36.1을 **고치지 않고** musl로 정적 링크한 파일이에요.

- 12단계: 리눅스용 진짜 네트워크 프로그램(`wget`, `nc`, `httpd`)이 우리 OS의 소켓 위에서 그대로 도는지 보려고 넣었어요.
- 19단계: 설정을 busybox 기본 설정(`make defconfig`)으로 넓혔어요. 명령 400개쯤(`applets.txt`)이 들어 있고,
  **이 OS의 기본 명령이 됐어요.** 로그인 셸은 busybox의 `ash`이고, `ls`, `cat`, `vi`, `less`, `top`, `ps`, `grep`,
  `sed`, `awk`, `tar`, `gzip`, `find`, `ping`, `ifconfig`, `ip` 같은 이름은 모두 `/bin/busybox`로 가는 심볼릭 링크예요
  (리눅스의 배치처럼 `/bin`, `/sbin`, `/usr/bin`, `/usr/sbin`에 나눠 둬요).

defconfig에서 바꾼 것(`busybox.config`):

- `STATIC=y`: 정적 링크(동적 링크는 아직 없어요).
- `TC` 끔: musl 헤더로는 빌드되지 않아요.
- `ASH_SLEEP` 끔: `sleep`이 셸 내장이 아니라 따로 도는 프로그램이 되게(작업 제어 시험용).
- `FEATURE_EDITING_VI` 켬: `set -o vi`로 vi식 줄 편집.
- `BASH_IS_ASH` 켬: `bash`라는 이름으로도 ash가 돌아요. (20단계부터는 진짜 bash가 `/bin/bash`에 있어서 이 링크는 만들지 않아요.)
- (20단계) `FEATURE_DEFAULT_PASSWD_ALGO="sha512"`: `passwd`가 SHA-512로 저장해요.

(20단계) `/bin/busybox`는 **setuid root(4755)**예요. busybox는 스스로 판단해서 `su`, `passwd`, `login`처럼 root 권한이 필요한 명령만
그 권한을 쓰고, 나머지 명령(`ls`, `cat` ...)은 시작하자마자 권한을 내려놓아요(`FEATURE_SUID`). `/etc/busybox.conf`는 없어도 돼요.
- `httpd`의 기본 인증 켬: 1.36.1에서 CGI만 켜고 인증을 끄면 `/`를 물을 때 `index.html` 대신 404가 나와요(리눅스에서도 같아요).

```
busybox --list                                      들어 있는 명령 모두
wget -O - http://10.0.2.2:8000/hello.txt            호스트의 웹 서버에서 받아 화면에
nc 10.0.2.2 9000                                    호스트와 TCP로 이야기하기
httpd -f -p 80 -h /www                              이 OS에서 웹 서버 (호스트에서 http://127.0.0.1:5580/)
```

(37단계) 설정에서 유니코드를 넓혔어요: `LOCALE_SUPPORT`, `UNICODE_USING_LOCALE`(글자 폭을 musl의 `wcwidth`로 재요, 콘솔과 같은 표),
`UNICODE_WIDE_WCHARS`, `UNICODE_COMBINING_WCHARS`, `LAST_SUPPORTED_WCHAR=0`(예전에는 767이라 U+02FF보다 큰 글자, 곧 한글이 `?`로 바뀌었어요).
`LANG=C.UTF-8`일 때(로그인 셸은 `/etc/profile`이 정해요) `less`와 `wc -m`이 한글을 글자로 다루고, ash의 줄 편집도 넓은 글자를 알아요. `vi`는 BusyBox에서 원래 UTF-8을 몰라서 한글이 `.`으로 보여요(한글 파일은 `nano`로).

다시 만들기: `sh c/busybox/build.sh` (musl-gcc, make, bzip2, 리눅스 커널 헤더가 필요해요).

## 라이선스

BusyBox는 GNU GPL 버전 2로 배포돼요. 소스는 https://busybox.net/downloads/busybox-1.36.1.tar.bz2
(SHA-256 `b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314`)이고,
설정 파일과 만드는 방법은 이 폴더에 있어요. 이 파일을 남에게 나눠 줄 때는 GPLv2에 따라
소스를 얻을 수 있는 곳도 같이 알려 줘야 해요.
