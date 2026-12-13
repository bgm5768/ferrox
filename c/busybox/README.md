# busybox (12단계)

[BusyBox](https://busybox.net) 1.36.1을 **고치지 않고** musl로 정적 링크한 파일이에요.
이 OS에서는 `/bin/busybox`로 들어가요. 리눅스용 진짜 네트워크 프로그램이 우리 OS의
소켓 위에서 그대로 도는지 보려고 넣었어요.

켜 둔 기능(`busybox.config`): `wget`, `nc`(서버 모드 `-l` 포함), `httpd`(CGI, 기본 인증 포함), 긴 옵션.
(`httpd`의 기본 인증을 켠 이유: 1.36.1에서 CGI만 켜고 인증을 끄면 `/`를 물을 때 `index.html` 대신 404가 나와요. 리눅스에서도 똑같아요.)

```
busybox wget -O - http://10.0.2.2:8000/hello.txt     호스트의 웹 서버에서 받아 화면에
busybox nc 10.0.2.2 9000                            호스트와 TCP로 이야기하기
busybox httpd -f -p 80 -h /www                      이 OS에서 웹 서버 (호스트에서 http://127.0.0.1:5580/, Ctrl+C로 멈춰요)
```

다시 만들기: `sh c/busybox/build.sh` (musl-gcc, make, bzip2가 필요해요).

## 라이선스

BusyBox는 GNU GPL 버전 2로 배포돼요. 소스는 https://busybox.net/downloads/busybox-1.36.1.tar.bz2
(SHA-256 `b8cc24c9574d809e7279c3be349795c5d5ceb6fdf19ca709f80cde50e47de314`)이고,
설정 파일과 만드는 방법은 이 폴더에 있어요. 이 파일을 남에게 나눠 줄 때는 GPLv2에 따라
소스를 얻을 수 있는 곳도 같이 알려 줘야 해요.
