[← 단계 목록](README.md) · [30단계 →](stage-30.md)

# 31단계: Python·git·pip에 TLS

[Alpine 대비 점검](../ROADMAP.md)에서 꼭 필요한데 빠진 것 하나가 TLS였어요. 21단계부터 curl은 https를 했지만, Python에는 `ssl`이 없었고 git은 https를 못 했고 `pip`도 없었어요. 에이전트가 패키지를 깔고 저장소를 받으려면 셋 다 필요해요. 이제 OpenSSL 3.5를 넣어 셋 다 돼요. 아래 GitHub·PyPI 예시는 VM이 인터넷에 닿을 때 이야기이고, 시험은 VM 안과 호스트의 https 서버로 했어요.

```
$ python3 -c 'import ssl; print(ssl.OPENSSL_VERSION)'
OpenSSL 3.5.5 27 Jan 2026
$ git clone https://github.com/bgm5768/ferrox
$ pip install requests
```

## 31단계에서 한 것

### OpenSSL 3.5.5 (`c/ports/build.sh`의 `openssl`)

- 우분투 보관소의 원본 소스(`openssl_3.5.5.orig.tar.gz`, sha256을 OpenSSL GitHub 릴리스 값과 맞춰 봄)를 musl-gcc로 정적 빌드해요.
- `Configure`에 `-static`을 주면(옵션으로든 `LDFLAGS`로든) OpenSSL이 스레드를 끄고 빌드해서, Python이 `OPENSSL_THREADS`가 없다며 `ssl`을 빼요. 그래서 설정은 그냥 하고 `make LDFLAGS=-static`으로 링크할 때만 정적으로 해요.
- 엔진·동적 모듈·async는 빼요(`no-engine no-dso no-module no-async`).
- `/usr/bin/openssl` 명령(정적)과 `/etc/ssl/openssl.cnf`가 들어가요. `openssl req`로 키·인증서를 만들고 `openssl s_client`로 서버를 확인할 수 있어요.

### Python `ssl`, `hashlib`

- Python 3.12.3을 `--with-openssl`로 다시 빌드했어요. OpenSSL은 `python3` 안에 정적으로 들어가요(Python 자체는 27단계처럼 musl 동적).
- `ssl`, `_hashlib`가 생겨서 `urllib`의 https, `hashlib.scrypt`, `pbkdf2_hmac`(OpenSSL 쪽)이 돼요.
- 인증서는 21단계의 모질라 루트 인증서 묶음 `/etc/ssl/certs/ca-certificates.crt`(= `/etc/ssl/cert.pem`)를 OpenSSL 기본 경로로 써요. 따로 설정할 것이 없어요.

### git https

- git 2.43을 libcurl(21단계의 curl 8.23, mbedTLS)과 같이 빌드해서 `/usr/libexec/git-core/git-remote-http`가 생겼어요. `git-remote-https`, `ftp`, `ftps`는 그 링크예요.
- `git clone https://…`가 돼요(시험은 VM 안 https 서버로 했어요). `git push`는 시험하지 않았어요. git의 TLS는 curl과 같은 mbedTLS예요.

### pip 24.0

- Python에 들어 있는 `ensurepip` 휠에서 pip 24.0을 꺼내 `/usr/lib/python3.12/site-packages/pip.zip`(미리 컴파일한 `.pyc`)으로 넣었어요. `pip.pth`가 zip을 경로에 더해요.
- `pip-24.0.dist-info`는 zip 밖 진짜 디렉터리에 둬요. zip 안에 두면 pip가 zip을 옛 egg로 보고 `DEPRECATION` 경고를 내고 자기를 두 번 보여 줬어요.
- `/usr/bin/pip`, `pip3`, `pip3.12`. `/etc/pip.conf`가 인증서 묶음을 가리키고, 버전 확인과 root 경고를 꺼요.
- C 컴파일러가 없어서 순수 Python 휠만 깔려요. C 확장을 소스에서 빌드해야 하는 패키지는 안 돼요.

### 빌드 바뀐 것

- `c/ports/build.sh`: curl을 `libcurl`(라이브러리와 헤더를 `$SYS`에 설치)과 `build_curl`로 나눴어요. git은 `zlib; libcurl` 뒤에 `CURLDIR`로 빌드해요. Python은 `openssl` 뒤에 빌드하고 pip를 꺼내요. curl 결과물은 바이트까지 같아요.
- `c/ports/src/pyzip.py`: zip 안 경로 앞부분, 파이썬이 아닌 데이터 파일(`--data`, pip의 `cacert.pem` 등), `*.dist-info` 빼기.
- `build.rs`: `openssl`, `openssl.cnf`, `git-remote-http`와 링크, `pip.zip`, `pip.pth`, `pip` 스크립트 셋, `pip-24.0.dist-info`.

### 그 밖에

- `uname -r`은 `31.0-ferrox`, 상태 줄은 `Ferrox stage 31`이에요. `man ferrox`의 GIT AND PYTHON 절과 `/README.txt`를 고쳤어요.

## 31단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| OpenSSL 빌드, git·Python·pip 빌드 | `c/ports/build.sh`, `c/ports/src/pyzip.py` | `sh c/ports/build.sh openssl git python` |
| 바이너리 | `c/ports/bin/openssl`, `openssl.cnf`, `git-remote-http`, `python3`, `python312.zip`, `pip.zip`, `pip-24.0.dist-info/` | `openssl version` |
| initrd에 넣기 | `build.rs` | `ls /usr/libexec/git-core`, `pip --version` |
| pip 설정 | `rootfs/etc/pip.conf` | `pip config list` |
| 시험 | `tools/run_tests.py` (`stage31_tests`) | `python3 tools/run_tests.py` |

## 잰 숫자

QEMU TCG(KVM 없음), CPU 2개. 30단계 숫자는 같은 컴퓨터에서 30단계 커밋(`e410ff7`)을 빌드해 쟀어요.

`python3`이 10,213,024 → 16,395,968바이트, 새로 `openssl` 5,875,800, `git-remote-http` 3,044,184, `pip.zip` 2,971,335바이트예요. initrd는 30,924,801 → 49,020,929바이트가 됐어요. 그래서 부팅이 느려졌어요(`tools/boot_time.py`, microvm 5번·pvh 3번 평균).

| | 30단계 | 31단계 |
|---|---|---|
| microvm 로그인까지 | 0.606초 | 0.705초 |
| microvm 커널 시간 | 521.1 ms | 648.5 ms |
| pvh 로그인까지 | 0.876초 | 0.935초 |
| pvh 커널 시간 | 734.0 ms | 789.1 ms |
| 메모리 | 193.7 MiB | 193.7 MiB |

VM 안에서(microvm): `python3 -c pass` 0.67초, `python3 -c 'import ssl'` 1.15초, VM 안 https 저장소에서 작은 휠 하나 `pip install` 8.70초였어요.

## 시험

시험 7개를 더해서 315개가 됐어요.

- Python `ssl`이 OpenSSL 3.5를 쓰고, `hashlib`의 `pbkdf2_hmac`·`scrypt` 값이 호스트 값과 같아요.
- `urllib`로 VM 안 https 서버(`tlsd`, 시험용 CA)에 TLS 1.3으로 접속하고, CA를 안 주면 `CERTIFICATE_VERIFY_FAILED`로 거절해요.
- `openssl req`로 키·인증서를 만들고 `openssl s_client`가 `Verify return code: 0 (ok)`를 내요.
- `git clone https://localhost/r.git`이 되고, 모르는 CA면 `unable to access`로 실패해요.
- `pip --version`, `pip list`에 경고가 없고 pip가 한 번만 나와요.
- VM 안 https 패키지 목록에서 휠을 `pip install`해서 실행하고 `pip uninstall`해요.
- 호스트의 https 서버에 CA를 주면 되고, 모르는 CA와 이름이 다른 인증서는 거절해요.

전체 시험(한 번에 274개를 돌려요): bios 274/274, uefi 274/274, pvh 273/274 → 고친 뒤 273/274. pvh 첫 실패는 호스트 https 시험이었어요. 시리얼 콘솔로 넣은 시험용 CA 파일이 깨져 있었어요. 그래서 `put_file`이 256자씩 넣고 sha256으로 확인해서 다르면 다시 넣게 고쳤어요. 고친 뒤 실패는 예전부터 TCG에서 가끔 실패하는 스케줄러 공평성(`csched`) 시험이었어요.

## 아직 안 되는 것

- C 컴파일러가 없어서 C 확장을 빌드해야 하는 pip 패키지는 못 깔아요(휠이 있는 순수 Python 패키지만).
- pip가 까는 곳은 램디스크라 껐다 켜면 사라져요. 디스크를 루트로 쓰는 건 다음(32단계) 일이에요.
- curl과 git은 아직 mbedTLS, Python과 `openssl` 명령은 OpenSSL이에요. 둘을 하나로 합치지 않았어요.
- initrd가 18 MB 커져서 부팅이 microvm TCG에서 약 0.1초 늦어졌어요.
