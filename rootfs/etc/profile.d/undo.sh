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
# 셸은 친 줄을 $HISTFILE에 적어요(busybox ash는 줄마다, bash는 끝날 때). 그걸 "명령이 바꾼 파일"로 치면 ls만 쳐도 undo가
# 엉뚱한 것을 되돌리니까, 이 파일은 커널에게 빼 달라고 해요.
if [ "${FERROX_UNDO:-}" = $$ ] && [ -n "${HISTFILE:-}" ]; then
    { echo "ignore $HISTFILE" > /proc/self/undo; } 2>/dev/null
fi
