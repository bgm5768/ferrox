-- 11단계: 리눅스용 Lua 5.4를 이 OS에서 그대로 다시 컴파일했어요.
-- 실행: lua /home/hello.lua
print("Hello from " .. _VERSION .. " on my_os!")

-- 표(table)와 함수
local function fib(n) if n < 2 then return n end return fib(n - 1) + fib(n - 2) end
local t = {}
for i = 1, 15 do t[#t + 1] = fib(i) end
print("fibonacci: " .. table.concat(t, " "))

-- 문자열 처리
local words = {}
for w in ("the quick brown fox jumps over the lazy dog"):gmatch("%a+") do words[#words + 1] = w end
table.sort(words)
print("sorted words: " .. table.concat(words, " "))

-- 파일 쓰고 읽기 (/tmp는 램디스크)
local f = assert(io.open("/tmp/lua-test.txt", "w"))
for i = 1, 3 do f:write("line ", i, "\n") end
f:close()
local n = 0
for _ in io.lines("/tmp/lua-test.txt") do n = n + 1 end
print("wrote and read " .. n .. " lines")
os.remove("/tmp/lua-test.txt")

-- 다른 프로그램 실행 (popen -> /bin/sh -c)
local p = io.popen("seq 1 4")
local sum = 0
for line in p:lines() do sum = sum + tonumber(line) end
p:close()
print("sum from seq 1 4 = " .. sum)

print(string.format("pi is about %.6f, 2^0.5 is about %.6f", math.pi, math.sqrt(2)))
print("time: " .. os.date("!%Y-%m-%d %H:%M UTC"))
