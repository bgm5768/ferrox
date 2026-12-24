"""(53단계) Firecracker로 켜기. **아직 진짜로 켜 보지 못했어요.**

이 저장소를 만드는 컴퓨터에는 KVM도 firecracker 프로그램도 없어요. 그래서 여기서 확인한 것은
설정 파일(JSON)과 명령줄의 모양뿐이에요(시험: tests/test_sdk.py). 써 보고 다르면 알려 주세요.

Firecracker는 vsock의 호스트 쪽을 스스로 하이브리드 UNIX 소켓으로 열어요. 그래서 우리 백엔드가 필요 없고,
소켓이 열린 뒤에는 QEMU로 켠 VM과 똑같이 써요.
"""

import json
import os
import shutil

from .errors import FerroxError


def binary():
    q = os.environ.get("FERROX_FIRECRACKER") or "firecracker"
    path = shutil.which(q)
    if not path:
        raise FerroxError("%s not found (install Firecracker, or set FERROX_FIRECRACKER)" % q)
    return path


def config(conf, uds="v.sock"):
    """Firecracker 설정(--config-file). uds는 Firecracker가 도는 폴더(상태 폴더)에서 본 경로예요."""
    if conf["network"]:
        # 네트워크는 호스트에 TAP 장치를 만들어야 해서(root 일) SDK가 대신하지 않아요.
        raise FerroxError("network=True is not supported with the firecracker backend yet")
    if conf["machine"] != "microvm" or conf["extra_args"]:
        raise FerroxError("machine= and extra_args= are only for the qemu backend")
    args = ["console=ttyS0", "reboot=k", "panic=1", "pci=off"]
    drives = []
    if conf["root_disk"]:
        # is_root_device면 Firecracker가 root=/dev/vda와 ro/rw를 명령줄에 붙여 줘요.
        drives.append({"drive_id": "root", "path_on_host": conf["root_disk"], "is_root_device": True, "is_read_only": bool(conf["root_readonly"])})
    if conf["data_disk"]:
        drives.append({"drive_id": "data", "path_on_host": conf["data_disk"], "is_root_device": False, "is_read_only": False})
    if conf["cmdline"]:
        args.append(conf["cmdline"])
    boot = {"kernel_image_path": conf["kernel"], "boot_args": " ".join(args)}
    if conf["initrd"]:
        boot["initrd_path"] = conf["initrd"]
    return {
        "boot-source": boot,
        "drives": drives,
        "machine-config": {"vcpu_count": conf["cpus"], "mem_size_mib": conf["memory"], "smt": False},
        "vsock": {"guest_cid": conf["cid"], "uds_path": uds},
    }


def command(conf, config_path="fc.json"):
    return [conf["firecracker"], "--no-api", "--config-file", config_path]


def write_config(conf, path):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(config(conf), f, indent=2)
