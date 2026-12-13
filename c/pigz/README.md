# pigz (13단계)

[pigz](https://zlib.net/pigz/) 2.8은 gzip과 같은 파일을 만드는 압축 프로그램인데, 입력을 128 KiB 조각으로 나눠
**여러 스레드가 한꺼번에** 압축해요(pthread의 뮤텍스와 조건 변수를 많이 써요). [zlib](https://zlib.net) 1.3.1과 함께
**고치지 않고** musl로 정적 링크한 파일이에요. 이 OS에서는 `/bin/pigz`로 들어가요. 우리 OS의 스레드(`clone`, `futex`)가
진짜 프로그램에서도 맞게 도는지 보려고 넣었어요.

```
pigz -p 4 -k 파일            스레드 4개로 압축해서 파일.gz를 만들어요(-k: 원래 파일은 남겨요)
pigz -d -c 파일.gz | wc -l   풀어서 화면(표준 출력)으로
pigz -l 파일.gz              압축 전후 크기
pigz -t 파일.gz              맞게 풀리는지 확인만
```

같은 입력이면 이 OS에서 만든 `.gz`와 리눅스에서 만든 `.gz`가 바이트까지 같아요(자동 테스트가 크기를 비교해요).

다시 만들기: `sh c/pigz/build.sh` (musl-gcc, make, xz, wget 또는 curl이 필요해요).

## 라이선스

pigz와 zlib은 둘 다 zlib 라이선스예요(자유롭게 써도 되고, 원래 만든 사람을 속이지 않고, 바꾼 판은 바꿨다고 밝히면 돼요).
pigz: Mark Adler. zlib: Jean-loup Gailly, Mark Adler. 소스는 고치지 않았어요.

- `pigz_2.8.orig.tar.xz` SHA-256 `bec34f9d61e28b9b069da9efd53e73d22cd207a4798ed664832dc9b17aa486aa`
  (우분투 보관소에 있는 원래 배포 파일, zlib.net/pigz의 2.8과 같은 소스)
- `zlib-1.3.1.tar.gz` SHA-256 `9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23`
