# (52단계) 비밀키 프록시에서 받은 환경 변수(대역 토큰, 프록시 주소)를 로그인 셸에 넣어요.
# 명령줄에 ferrox.secrets=가 있는데 아직 안 왔으면 2초까지만 기다려요. 없거나, 프록시에 못 이었다는
# 표시(secrets.failed, /sbin/secrets-start가 남겨요)가 있으면 바로 지나가요.
read -r _line 2>/dev/null < /proc/cmdline
case " $_line" in
*" ferrox.secrets="*)
    _n=0
    while [ ! -s /run/ferrox/secrets.env ] && [ ! -e /run/ferrox/secrets.failed ] && [ $_n -lt 20 ]; do sleep 0.1; _n=$((_n + 1)); done ;;
esac
# '.'으로 읽으면 못 읽을 때(정책 안) ash가 profile을 통째로 그만둬서, cat으로 읽어요.
# 파일은 root만 쓸 수 있고, /bin/secrets가 "export 이름='값'" 줄뿐인지 확인한 다음에 적어요.
[ ! -s /run/ferrox/secrets.env ] || eval "$(cat /run/ferrox/secrets.env 2>/dev/null)"
unset _line _n
