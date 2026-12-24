#!/bin/sh
# (50단계) undo demo: 폴더를 통째로 지우고 되돌려 보여 주는 시연이에요. `undo demo`로 불러요(-q: 쉬지 않고).
# busybox ash만 있는 핵심판에서도, root가 아니어도 돼요. $HOME에 임시 폴더를 만들고 끝나면 지워요.
# 셸이 기록 중이든 아니든 똑같이 보이도록 `undo run`이 알려 주는 명령 번호로 되돌려요.

slow=1
[ "${1:-}" = -q ] && slow=
[ -t 1 ] || slow=
case ${LC_ALL:-${LANG:-}} in *UTF-8* | *utf8* | *UTF8*) korean=1 ;; *) korean= ;; esac
bold= plain=
[ -t 1 ] && bold=$(printf '\033[1m') plain=$(printf '\033[0m')

rest() { [ -z "$slow" ] || sleep "$1"; }
say() {
    echo
    echo "$bold# $1$plain"
    [ -z "$korean" ] || echo "$bold# $2$plain"
    rest 2
}
do_it() {
    echo "\$ $*"
    "$@"
}
# 한 명령으로 기록하며 실행하고, 그 번호를 id에 넣어요.
record() {
    echo "\$ undo run -v -- $*"
    undo run -v -- "$@" 2> ../note
    cat ../note
    id=$(sed -n 's/^undo: command \([1-9][0-9]*\)$/\1/p' ../note)
    if [ -z "$id" ]; then
        echo "undo demo: no command was recorded, so there is nothing to show (try it in a new login shell)" >&2
        exit 1
    fi
    rest 2
}
# 폴더의 모든 이름과 권한, 파일마다 SHA-256
picture() {
    find memories -exec stat -c '%A %n' {} + | sort
    find memories -type f -exec sha256sum {} + | sort
}
same() {
    if [ "$(picture 2>&1)" = "$before" ]; then
        say "Everything is back: $count files, same names, same permissions, same SHA-256." \
            "모두 돌아왔어요. 파일 ${count}개의 이름, 권한, SHA-256이 지우기 전과 똑같아요."
    else
        say "Something is different from before. This should not happen." "처음과 다른 것이 있어요. 이러면 안 돼요."
        exit 1
    fi
}

command -v undo > /dev/null || { echo "undo demo: the undo command is not here" >&2; exit 1; }
home=${HOME:-/tmp}
[ -w "$home" ] || home=/tmp
work=$(mktemp -d "$home/undo-demo.XXXXXX") || exit 1
trap 'cd / && rm -rf "$work"' EXIT
trap 'exit 130' INT TERM HUP
mkdir -p "$work/home/memories/photos" "$work/home/memories/letters" && cd "$work/home" || exit 1
for name in beach birthday grandma; do
    seq 1 400 | sed "s/^/$name /" > "memories/photos/$name.jpg"
done
echo "Dear mom, I am doing fine. See you on Sunday." > memories/letters/to-mom.txt
echo "Remember the summer we built that boat?" > memories/letters/to-an-old-friend.txt
chmod 600 memories/letters/to-mom.txt
before=$(picture)
count=$(find memories -type f | wc -l)
count=$((count))

say "1. A folder with photos and letters. There is no backup." "1. 사진과 편지가 든 폴더예요. 백업은 없어요."
do_it ls -R memories
rest 2
say "Someone deletes all of it by mistake." "누가 실수로 통째로 지웠어요."
record rm -rf memories
do_it ls -R memories
rest 2
say "It is gone. Now undo that command." "사라졌어요. 이제 그 명령을 되돌려요."
do_it undo "$id" || exit 1
rest 2
do_it ls -R memories
same

cat > ../tidy.sh << 'END'
echo "(tidied up)" > memories/letters/to-mom.txt
mv memories/photos memories/old
chmod 000 memories/old/beach.jpg
rm memories/letters/to-an-old-friend.txt
for i in 1 2 3; do echo junk > memories/junk$i.tmp; done
END
say "2. A script that overwrites, renames, deletes, locks and litters." "2. 덮어쓰고, 이름을 바꾸고, 지우고, 잠그고, 어지르는 스크립트예요."
do_it cat ../tidy.sh
rest 2
record sh ../tidy.sh
do_it ls -R memories
rest 2
say "One undo takes back everything the script did." "되돌리기 한 번이면 스크립트가 한 일이 모두 없던 일이 돼요."
do_it undo "$id" || exit 1
rest 2
do_it ls -R memories
same

echo
echo "Try it: delete something, then type undo. More: undo list, undo -h, man undo."
[ -z "$korean" ] || echo "직접 해 보세요: 무언가 지운 뒤 undo 를 치면 돼요. 더 보기: undo list, undo -h, man undo."
