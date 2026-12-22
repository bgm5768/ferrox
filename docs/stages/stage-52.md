[← 단계 목록](README.md) · [51단계 →](stage-51.md)

# 52단계: 비밀키는 VM 밖에

[로드맵](../ROADMAP.md) C묶음의 "비밀키 VM 밖"을 했어요. 에이전트가 OpenAI나 GitHub를 쓰려면 API 키가 필요해요. 지금까지는 그 키를 VM 안의 환경 변수나 파일에 넣어야 했고, 그러면 VM 안에서 도는 어떤 프로그램이든(에이전트가 받아 온 스크립트도) 키를 읽어 밖으로 보낼 수 있었어요.

이제 진짜 키는 호스트의 작은 프록시(`tools/secret_proxy.py`)만 알아요. VM은 **대역 토큰**(`fxs_...`)과 프록시 주소만 받아요. 대역 토큰은 프록시를 켤 때마다 새로 만들어요(VM을 켤 때마다가 아니에요. 같은 프록시에 이은 VM들은 같은 토큰을 써요). VM 안 프로그램이 대역 토큰으로 부르면, 프록시가 확인하고 진짜 키로 바꿔서 설정에 적힌 곳에만 보내요. 대역 토큰은 그 프록시 밖에서는 아무 쓸모가 없어요.

```
root@ferrox:~# secrets
openai: OPENAI_BASE_URL OPENAI_API_KEY
github-git: git
root@ferrox:~# echo $OPENAI_BASE_URL; echo $OPENAI_API_KEY
http://10.0.2.2:8787/openai/v1
fxs_openai_M0nQe_s4Cob9IevMTnjnXoNWBFVw5_4npUaAQ4BrJ6M
root@ferrox:~# curl -s -H "Authorization: Bearer $OPENAI_API_KEY" -X DELETE $OPENAI_BASE_URL/models/x
{"error": {"type": "ferrox_secret_proxy", "message": "secret proxy: this method and path are not allowed for this service"}}
root@ferrox:~# sandbox -f keyless -- wget -T 3 -O- http://10.0.2.2:46165/
Connecting to 10.0.2.2:46165 (10.0.2.2:46165)
wget: can't connect to remote host (10.0.2.2): Permission denied
```

(위 화면은 시험용 가짜 서버와 지어낸 키로 찍었어요. 진짜 OpenAI, Anthropic, GitHub에는 아직 이어 보지 않았어요.)

## 쓰는 법

1. 호스트에 설정을 적어요. `~/.config/my_os/secrets.conf`이고 나만 읽을 수 있어야 해요. 키는 여기 적지 않고, 어디서 읽을지만 적어요.

```
$ mkdir -p -m 700 ~/.config/my_os
$ touch ~/.config/my_os/secrets.conf && chmod 600 ~/.config/my_os/secrets.conf
```

```
service openai
  preset openai
  secret env:OPENAI_API_KEY
service github-git
  preset github-git
  secret file:~/.config/my_os/github-token
  rate 60/min
```

2. 설정을 확인하고 프록시를 켜요. `check`는 키 값을 보여 주지 않아요.

```
$ python3 tools/secret_proxy.py check
$ python3 tools/secret_proxy.py serve
secret proxy on 127.0.0.1 port 8787: openai, github-git
start the VM with (microvm, pvh):
  MYOS_APPEND='ferrox.secrets=10.0.2.2:8787,8QbITDGGEZ-IBO0tPxsMyQ'
or inside a running VM, as root:
  secrets connect 10.0.2.2:8787 8QbITDGGEZ-IBO0tPxsMyQ
```

3. 보여 준 대로 VM을 켜요: `MYOS_APPEND='ferrox.secrets=...' cargo run -- microvm`. bios와 uefi는 커널 명령줄이 없어서, 켠 다음 root로 `secrets connect ...`를 쳐요.

로그인하면 환경 변수가 들어 있어요. `git clone https://github.com/...`은 저절로 프록시로 가고, 저장소 설정(`.git/config`)에는 원래 주소만 남아요.

### 무엇이 그냥 되고, 무엇에 한 줄이 더 필요한가요

preset은 자주 쓰는 길만 열어요. 나머지는 403이고, 설정에 `allow+` 줄을 더하고 프록시를 다시 켜야 돼요. 32 MiB보다 큰 파일이나 push는 `body 200M` 같은 줄도 필요해요. (진짜 서비스에는 아직 이어 보지 않았어요.)

| preset | 그냥 되는 것 | 한 줄 더 적어야 되는 것 |
|---|---|---|
| `openai` | 모델 목록, chat completions, responses, embeddings, moderations, 그림, 소리 | 파일 `allow+ GET,POST,DELETE /v1/files*`<br>배치 `allow+ GET,POST /v1/batches*`<br>저장된 답 다시 읽기 `allow+ GET /v1/responses/*` |
| `anthropic` | messages, 토큰 세기, 모델 목록 | 배치 `allow+ GET,POST /v1/messages/batches*`<br>파일 `allow+ GET,POST,DELETE /v1/files*` |
| `github` | 읽기(`GET`) 모두 | 이슈·PR 쓰기 `allow+ POST,PATCH /repos/이름/저장소/*`<br>GraphQL `allow+ POST /graphql`(그 키로 할 수 있는 쓰기가 모두 열려요) |
| `github-git` | clone, fetch, pull | push `allow+ POST */git-receive-pack` |

- OpenAI와 Anthropic의 SDK는 주소와 키를 환경 변수에서 읽어요. GitHub API 라이브러리는 주소를 직접 넣어 줘요. PyGithub라면:

```python
import os
from github import Auth, Github
g = Github(base_url=os.environ["GITHUB_API_URL"], auth=Auth.Token(os.environ["GITHUB_TOKEN"]))
for issue in g.get_repo("acme/widgets", lazy=True).get_issues():
    print(issue.number, issue.title)
```

`lazy=True`가 필요해요. 프록시는 답 본문에 적힌 `https://api.github.com/...` 주소는 고치지 않는데(머리의 `Location`, `Link`만 고쳐요), PyGithub는 저장소를 먼저 읽어 오면 그 주소를 따라가려다 멈춰요. (PyGithub 2.6.1의 코드를 읽고 적었고, 돌려 보지는 않았어요.)

- `gh` 명령은 `GITHUB_API_URL`을 보지 않고 https 주소로만 가서 이 프록시를 거치지 못해요.
- 변수는 로그인 셸에만 들어가요. `ssh 호스트 명령`, cron, `su - 사용자 -c 명령`에는 없으니 앞에 `eval "$(secrets env)"`를 붙여요.
- **세션과 대역 토큰은 24시간 뒤에 끝나요**(`--ttl 시간`, 0이면 끝나지 않아요). 끝났거나 프록시를 다시 켰으면 VM 안에서 401이 나와요. 프록시를 (다시) 켜고, VM에서 root로 `secrets connect 주소:포트 새세션`을 쳐요. 프록시가 켤 때 그 줄을 그대로 보여 줘요.

## 설정 파일

| 줄 | 뜻 |
|---|---|
| `service 이름` | 여기부터 서비스 하나. 이름은 `a-z0-9-` 20글자까지 |
| `preset 이름` | 아래 줄들을 미리 채워 줘요: `openai`, `anthropic`, `github`(API), `github-git`(clone, fetch) |
| `upstream https://주소` | 보낼 곳. `http`는 `127.0.0.1`, `::1`, `localhost`만 돼요 |
| `secret env:이름` / `secret file:/경로` | 진짜 키를 읽을 곳. 파일도 0600이어야 해요. 키를 그대로 적으면 거절해요 |
| `auth bearer` / `auth header 이름` / `auth basic 사용자` | 진짜 키를 붙이는 모양 |
| `allow 메서드 경로` | 허락할 것. `allow GET,POST /v1/*`. `*`는 `/`를 포함해 무엇이나. 한 줄도 없으면 모두 막아요. preset의 `allow`는 모두 빠져요 |
| `allow+ 메서드 경로` | 같은 모양이고, preset의 `allow`에 더해요 |
| `env 이름=값` | VM에 알려 줄 변수. `${url}`은 프록시 주소, `${token}`은 대역 토큰 |
| `git https://주소/` | git이 이 주소 대신 프록시를 부르게 해요 |
| `rate 60/min`, `body 32M` | 한도. `body`는 안 적으면 32M, `rate`는 안 적으면 한도가 없어요 |

- **같은 종류의 줄을 직접 적으면 preset의 그 종류 줄은 모두 바뀌어요.** 그래서 `allow`를 더 좁게도 적을 수 있어요. 더하기만 하려면 `allow+`를 써요. 지금 무엇이 허락되는지는 `check`가 보여 줘요.
- preset의 `allow`는 일부러 좁아요. `openai`에는 `/v1/realtime/client_secrets`처럼 VM 밖에서도 통하는 진짜 키를 새로 내주는 길이 없고, `github`는 읽기(`GET`)만, `github-git`은 받기만 돼요. push까지 하려면:

```
service github-git
  preset github-git
  secret file:~/.config/my_os/github-token
  allow+ POST */git-receive-pack
```

- 오류 글은 줄 번호만 알려 주고 줄의 내용은 되비추지 않아요. 실수로 키를 적었을 수 있어서요.

## 프록시가 지키는 것

VM 안의 공격자, 호스트의 다른 프로그램, 호스트 브라우저의 웹 페이지가 각각 무엇을 해 볼지 생각하고 만들었어요.

| 해 볼 일 | 막는 법 |
|---|---|
| 대역 토큰을 맞혀 보기, 다른 서비스 것 쓰기 | 서비스마다 32바이트 무작위, 켤 때마다 새로, 24시간 뒤 끝(`--ttl`). `hmac.compare_digest`로 견줘요 |
| 허락하지 않은 곳 부르기 | 보낼 곳은 설정의 upstream 하나뿐이고 리다이렉트를 따라가지 않아요. 경로에 `..`, `//`, `\`, `%2f`, `%00`, 두 번 감싼 `%252e` 같은 것이 있으면 400이에요 |
| 요청 밀반입 | `Content-Length`와 `Transfer-Encoding`이 같이 오거나 둘씩 오는 것, 접힌 헤더, 조각 확장 등 애매한 것은 모두 400. 연결 하나에 요청 하나만 받아요 |
| 메서드·경로를 헤더로 바꿔치기 | `X-HTTP-Method-Override`, `X-Original-URL` 등을 떼요. `TRACE`와 `CONNECT`는 `allow * *`여도 막아요 |
| 자기 키로 바꿔서 자료를 자기 계정으로 빼내기 | 손님이 보낸 `Authorization`, `x-api-key`, `Cookie` 등을 모두 떼고 진짜 것 하나만 넣어요 |
| 답에 되비친 키 읽기 | 답 머리 전체와 본문에서 키를 찾아 대역 토큰으로 바꿔요. 그대로, base64(더 긴 글의 한가운데도), Basic, URL, JSON, HTML, 16진수 모양까지 봐요. 조각 경계에 걸쳐도 잡아요. 압축된 답은 볼 수 없어서 502예요 |
| 답을 조금씩 잘라 받아 키를 이어 붙이기 | `Range` 헤더를 떼요 |
| upstream의 로그인 쿠키 받기 | `Set-Cookie`를 넘기지 않아요 |
| 가짜 upstream 세우기 | 인증서와 이름을 언제나 확인해요. 끄는 옵션이 없어요 |
| 웹 페이지가 `127.0.0.1:8787` 부르기 | `Host`가 숫자 주소나 점 없는 이름이 아니면 403(DNS rebinding), `Origin`이나 `Sec-Fetch-Site`가 있으면 403 |
| 호스트의 다른 사용자가 `ps`에서 세션을 보고 토큰 받아 가기 | 리눅스에서는 `/proc/net/tcp`로 연결한 사람을 보고, 프록시와 같은 사용자(또는 root)만 받아요 |
| 호스트 메모리·디스크 채우기 | 연결 64개, 받는 중인 본문 모두 더해 256 MiB, 기록 파일 16 MiB(넘으면 `.1`로) |
| 말없이 연결만 해서 자리 64개를 다 차지하기 | 요청의 머리는 10초 안에 다 와야 해요(한 글자씩 보내도). 자리가 없으면 다음 연결은 바로 503을 받고 기록에 남아요 |

- 요청(경로, 헤더, 본문)에 **진짜 키**가 보이면 403으로 막고 기록에 `"leak": true`를 남겨요. 키가 이미 VM 안에 들어가 있다는 뜻이니 그 키는 바꿔야 해요.
- 기록은 요청마다 JSON 한 줄이에요(`--log 파일`, 없으면 표준 오류). 쿼리와 헤더는 적지 않고, 경로에 키나 토큰이 있으면 `(hidden)`으로 적어요.

```
{"t": 1797957332.523, "service": "openai", "method": "DELETE", "path": "/openai/v1/models/x", "status": 403, "in": 0, "out": 125, "ms": 7, "error": "allow"}
```

### 만들면서 찾은 구멍: 키를 한 글자씩 맞히는 길

처음 만든 판은 답을 흘려 보낼 때 "조각의 끝이 키의 앞부분과 같으면" 그만큼 붙잡아 뒀어요. 그러면 조각 크기가 달라져서, 답의 내용을 고를 수 있는 공격자(자기가 올린 파일을 GitHub에서 읽기)는 `sk-a`, `sk-b`, `sk-c` … 가운데 무엇이 맞는지 알 수 있어요. 한 글자씩 맞히면 긴 키도 금방이에요. 찾는 데 걸리는 시간도 같은 창구가 돼요.

- 이제 조각의 끝은 키와 견주지 않고, 마지막 빈칸이나 줄바꿈 뒤를 붙잡아요(최대 4 KiB). SSE의 사건은 줄바꿈으로 끝나서 기다리지 않아요.
- 찾는 일은 글 길이로 정한 시간을 채우고 답해요. 켤 때 그 컴퓨터에서 가장 느린 글을 재서 두 배로 잡아요. 글마다 다섯 번 재서 가장 짧은 것을 봐요. 한 번만 재면, 켤 때 컴퓨터가 바빴던 만큼 켜져 있는 내내 느려요.

| 헤더만 한 글 16 KiB에서 찾기(4,000번 평균) | 키에 있는 글자(`s`)로 채운 글 | 키에 없는 글자(`<`)로 채운 글 | 차이 |
|---|---|---|---|
| 시간을 채우기 전 | 87.7 µs | 3.1 µs | 84.7 ± 0.1 µs |
| 채운 뒤 | 451.5 µs | 452.4 µs | 0.9 ± 2.2 µs(흔들림 안) |

## VM 안

- **서비스 `secrets`**(`/sbin/secrets-start`): 커널 명령줄에 `ferrox.secrets=주소:포트,세션`이 있으면 대역 토큰을 받아 `/run/ferrox/secrets.env`(root만 쓰고 누구나 읽기)에 적어요. 없으면 쉬어요.
- **`/etc/profile.d/secrets.sh`**: 로그인 셸(bash, ash)이 그 파일을 읽어요. 아직 안 왔으면 2초까지만 기다려요. 두 번 해 봐도 프록시에 못 이으면 서비스가 `/run/ferrox/secrets.failed`를 만들고, 그때부터는 기다리지 않아요. 이어지면 지워져요.
- **`secrets` 명령**: 받은 서비스와 변수 이름 보기, `secrets env`(값까지), `secrets connect`(켜진 VM을 잇기), `secrets scan`.
- 받은 글은 root의 로그인 셸이 읽어요. 그래서 `export 이름='값'` 줄이 아닌 것이 하나라도 있거나 `PATH`, `LD_PRELOAD` 같은 이름이 있으면 모두 버려요. 프록시 포트를 다른 프로그램이 차지했을 때를 위해서예요.
- **`secrets scan`**: 환경 변수, 집, `/etc`, `/tmp`에서 진짜 키처럼 생긴 글자(`sk-`, `ghp_`, `github_pat_`, `AKIA`, `xox`, PEM 비밀 키)를 찾아요. 앞 네 글자만 보여 주고, 찾으면 1로 끝나요.

```
root@ferrox:~# secrets scan
/root/.env: sk-F... (27 characters)
secrets: these look like real keys. move them to the proxy on the host and make new ones
```

- **정책 `keyless`**: `agent` 정책과 비슷하지만 바깥은 프록시(`10.0.2.2:8787`)뿐이에요. DNS도 막혀요. `sandbox -f keyless -- bash -l`. 프록시가 다른 포트나 주소(`--host`)에 있으면 `-c tcp:주소:포트`를 더해요.

## 덤으로 고친 것

- `MYOS_APPEND`(커널 명령줄에 덧붙일 글)가 루트 디스크(`MYOS_ROOT`)로 켤 때만 듣고, 보통처럼 램디스크로 켜면 말없이 버려졌어요. 이제 microvm과 pvh에서 언제나 들어요.

## 52단계에서 바뀐 것 한눈에

| 바뀐 것 | 파일 | 확인하는 방법 |
|---|---|---|
| 프록시 | `tools/secret_proxy.py` | `python3 tools/secret_proxy.py check` |
| 대역 토큰 받기 | `rootfs/sbin/secrets-start`, `rootfs/etc/services` | `svc`, `cat /var/log/secrets.log` |
| 로그인 셸에 넣기 | `rootfs/etc/profile.d/secrets.sh` | `echo $OPENAI_BASE_URL` |
| `secrets` 명령 | `rootfs/bin/secrets` | `secrets`, `secrets scan` |
| `keyless` 정책 | `rootfs/etc/ferrox/policy/keyless.policy` | `sandbox -t /etc/ferrox/policy/keyless.policy` |
| `MYOS_APPEND` | `src/main.rs` | `cat /proc/cmdline` |
| 설명서 | `rootfs/usr/share/man/man7/ferrox.7` | `man ferrox`의 SECRETS |
| 시험 | `tools/test_secret_proxy.py`, `tools/stage52_tests.py` | 아래 |

전체판과 핵심판에 모두 들어 있어요. 커널은 바뀌지 않았어요.

## 잰 숫자

QEMU TCG(KVM 없음), CPU 2개.

| | 41단계 | 52단계만 더함 |
|---|---|---|
| 핵심판 램디스크 | 2,535,755바이트 | 2,543,617바이트 |
| 전체판 램디스크 | 48,525,313바이트 | 48,533,505바이트 |
| 핵심판 microvm 로그인까지(5번 평균씩) | 0.333, 0.359초 | 0.332, 0.394, 0.335, 0.352초 |
| 전체판 microvm 로그인까지(5번 평균씩) | 0.353, 0.351초 | 0.360, 0.375, 0.350, 0.342초 |

부팅 시간은 흔들림 안이에요. (이 표는 처음 만든 판에서 쟀어요. 그 뒤에 스크립트 몇 줄이 늘어난 것은 안 들어 있어요.)

프록시는 호스트 안에서 가짜 서버로 쟀어요. 답에서 찾을 키가 많을수록 느려서 서비스 수마다 쟀어요. 다른 시험이 같이 도는 컴퓨터(CPU 4개)라 여러 번 가운데 가장 빠른 것이에요.

| | 바로 | 서비스 1개 | 2개 | 4개 |
|---|---|---|---|---|
| 작은 요청 하나(300번 중앙값, 세 번 가운데) | 0.19 ms | 3.9 ms | 4.1 ms | 4.2 ms |
| 200 MiB 받기(18번 가운데) | 4,188 MB/s | 41 MB/s | 30 MB/s | 19 MB/s |
| 프록시의 메모리 | | 약 30 MB | 약 30 MB | 약 30 MB |

## 시험

- `python3 tools/test_secret_proxy.py`: VM 없이 프록시만, 77개, 약 30초예요(그 가운데 10초는 느린 손님이 정말 10초 뒤에 끊기는지 기다리는 시간). 키의 모든 모양을 모든 자리에서 잘라 보기, 이상한 경로 20가지, 애매한 요청 21가지, 틀린 설정, 되비치는 서버, SSE가 바로 오는지, 인증서, 한도, 자리 64개가 찼을 때, 다른 사용자, 기록에 키와 토큰이 없는지를 봐요. 답의 길이를 다르게 세는 옛 파이썬(3.11.7, 3.12.1까지)도 흉내 내 봐요.
- `python3 tools/stage52_tests.py`: microvm을 네 번 켜서(전체판, 핵심판, `ferrox.secrets=` 없는 핵심판, 프록시가 꺼져 있는 핵심판) 처음부터 끝까지, 27개, 약 100초예요. `run_tests.py`도 이것을 불러요.
  - 첫 로그인 셸(bash, ash)에 변수가 있고, busybox `wget`, Python `urllib`, `curl`, `git clone`이 대역 토큰으로 되고, 가짜 서버는 진짜(지어낸) 키를 받았어요.
  - 로그인 셸이 아닌 셸은 `eval "$(secrets env)"`로 변수를 받아요. 프록시가 꺼져 있으면 로그인이 기다리지 않아요(0.08초, 표시가 없으면 2초).
  - `keyless` 정책 안에서 프록시는 되고, 직접 접속과 DNS는 막혀요.
  - **VM의 RAM 전체(192 MiB)를 QEMU로 떠서 찾았어요.** 대역 토큰은 나오고, 진짜 키는 그대로, 거꾸로, base64, 16진수, UTF-16 어느 모양으로도 나오지 않았어요.

| 실행 | 결과 |
|---|---|
| `test_secret_proxy.py`(Python 3.11, 3.12, 3.13) | 77/77 셋 다 |
| `stage52_tests.py` | 27/27 |
| 핵심판 PVH(`run_tests.py core pvh`), 51단계와 합친 뒤 | 40/40 |
| 전체판 PVH(`run_tests.py pvh`), 51단계와 합친 뒤 | 451/451 |
| 전체판 microvm에서 29, 30, 32, 38, 39, 40, 41단계 시험만 골라서, 처음 만든 판 | 57/57 |

`bios`와 `uefi` 전체 시험은 이 가지에서 돌리지 않았어요. Python 3.8은 이 컴퓨터에 없어서 문법만 확인했어요. 위 설정의 push 줄은 가짜 서버에 진짜 `git push`(3 MB)를 해 봤어요: 있으면 올라가고, 없으면 403이에요.

## 아직 안 되는 것

- **키를 지킬 뿐, 자료가 새는 것은 다 못 막아요.** VM 안의 에이전트는 허락된 길로는 무엇이든 보낼 수 있어요. 모델 회사의 웹 검색이나 원격 도구 기능을 부르면, 그 회사 서버를 거쳐 다른 곳에 닿을 수도 있어요. `allow`는 메서드와 경로만 보고 쿼리와 본문은 안 봐요.
- `keyless` 정책은 `sandbox`로 띄운 작업에만 걸려요. 정책 밖의 root는 바깥으로 바로 나갈 수 있어요(키는 없어요).
- VM과 프록시는 사용자 네트워크(`10.0.2.2`)로 이어져요. 네트워크 카드 없이 vsock으로 잇는 길은 53단계에서 오고, 여기에는 없어요.
- 세션(대역 토큰을 받아 가는 표)은 QEMU 명령줄에 있어서 호스트의 `ps`에 보여요. 리눅스에서는 다른 사용자의 연결을 막지만, macOS와 Windows에서는 막지 못해요. 같은 사용자의 다른 프로그램은 어디서도 못 막아요. QEMU를 다른 사용자로 띄우면(예: libvirt) 프록시가 거절해요.
- 세션 하나로 설정의 서비스를 모두 받아요. VM마다 다른 키를 주려면 설정과 포트를 나눠 프록시를 여러 개 띄워요.
- 답에서 키를 찾는 것은 아는 모양뿐이에요. upstream이 키의 일부만 보여 주거나(`sk-...abcd`) 다른 방법으로 바꿔 되비추면 그대로 지나가요. 압축해서 보낸 요청 본문 안의 키(`leak` 알림)도 못 봐요.
- 시간으로 새는 길은 흔들림 안으로 줄였을 뿐, 이론으로 없앤 것은 아니에요.
- 다른 주소로 가는 리다이렉트는 그대로 넘겨줘요. GitHub의 압축 파일 받기처럼 주소에 짧은 임시 표가 든 것은 VM이 보게 돼요.
- 프록시가 2초 안에 답하지 않으면 첫 로그인 셸에는 변수가 없고, 이어진 다음의 로그인부터 있어요.
- 자리 64개는 프록시 하나에 이은 모두가 나눠 써요. 토큰이 있는 프로그램이 긴 답이나 느린 본문으로 자리를 오래 차지하는 것은 막지 않아요.
- WebSocket(실시간 API), HTTP/2, 이어받기(`Range`)는 안 돼요. 회사 프록시(`HTTPS_PROXY`)를 거쳐 나가지도 못해요.
- 요청마다 upstream에 새로 접속해서, 멀리 있는 서버에는 TLS 인사만큼 더 걸려요.
