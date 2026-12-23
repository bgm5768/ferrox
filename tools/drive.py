"""(50단계) python3 tools/drive.py REPO disk|ram|core CMD... : microvm을 켜고 명령을 차례로 쳐서 결과를 보여 줘요.
REPO는 이 저장소의 폴더예요. NOFWD=1이면 호스트 포트를 안 이어서 다른 시험과 함께 돌 수 있어요."""
import os, sys
repo, kind, *cmds = sys.argv[1:]
sys.path.insert(0, repo + "/tools"); os.chdir(repo)
import run_tests as rt
os.environ["MYOS_PKG_KEYS"] = os.path.join(rt.KEYS_DIR, "public"); os.environ["MYOS_TEST_IMAGE"] = "1"
if "NOFWD" in os.environ: os.environ["MYOS_NET"] = "-netdev user,id=net0 -device virtio-net-device,netdev=net0"
env = {"MYOS_SMP": "2"}
if kind == "disk": env.update(MYOS_ROOT="disk", MYOS_ROOT_FRESH="1")
if kind == "core": env["MYOS_PROFILE"] = "core"
m = rt.SerialMachine([], env)
try:
    assert m.boot(120), m.output()[-1500:]
    for c in cmds:
        if c == "REBOOTLOGIN":
            continue
        print("$ " + c); print(m.run(c, 60)); sys.stdout.flush()
finally:
    m.quit()
