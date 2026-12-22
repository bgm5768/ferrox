#!/bin/sh
# ssh로 clone, push할 때 상대가 부르는 이름
exec /disk/bin/git upload-archive "$@"
