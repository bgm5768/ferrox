# (50단계) 로그인 셸이 되돌리기 기록을 스스로 켜요. 설정은 /etc/ferrox/undo.conf (login=on, off, strict).
# 로그인마다 도니까 프로그램을 하나도 띄우지 않고 셸 내장 명령만 써요(bash와 busybox ash 둘 다).
# FERROX_UNDO=pid: 이 셸이 이미 켰다는 표시예요. exec로 셸을 바꾸거나 undo on이 띄운 셸이면 다시 켜지 않아요.
# 안 되면(정책 안, 이미 봉한 기록 안, 옛 커널) 조용히 넘어가요.
if [ "${FERROX_UNDO:-}" != $$ ] && [ -w /proc/self/undo ] && [ -r /etc/ferrox/undo.conf ]; then
    _undo_v=
    while IFS='=' read -r _undo_k _undo_v; do
        [ "$_undo_k" = login ] && break
        _undo_v=
    done < /etc/ferrox/undo.conf
    case ${_undo_v%%[!a-z]*} in
        on) _undo_v=on ;;
        strict) _undo_v='on strict' ;;
        *) _undo_v= ;;
    esac
    if [ -n "$_undo_v" ] && { echo "$_undo_v" > /proc/self/undo; } 2>/dev/null; then
        export FERROX_UNDO=$$
    fi
    unset _undo_k _undo_v
fi
# busybox ash는 줄을 칠 때마다 그 줄을 $HISTFILE에 덧붙여요. 그러면 ls만 쳐도 "파일을 바꾼 명령"이 되어 undo가 엉뚱한
# 것을 되돌려요. 그래서 기록하는 ash는 친 줄을 파일에 남기지 않아요(위 화살표는 그대로 돼요). bash는 끝날 때만 써서 괜찮아요.
# (/dev/null로 하면 안 돼요: 줄이 많아지면 ash가 새 파일을 만들어 그 이름으로 바꿔치기해요.)
if [ "${FERROX_UNDO:-}" = $$ ] && [ -z "${BASH_VERSION:-}" ]; then
    HISTFILE=
fi
