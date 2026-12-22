"""(53단계) Ferrox 호스트 SDK: 작은 VM을 켜고, 안에서 명령을 돌리고, 결과와 커널 기록을 받아요.

    import ferrox
    with ferrox.VM.start() as vm:
        r = vm.run("uname -a")
        print(r.text, r.exit_code)

파이썬 3.10+ 표준 라이브러리만 써요. 자세한 것은 sdk/python/README.md에 있어요.
"""

from .errors import CommandError, FerroxError, ProtocolError, VMError
from .policy import Policy
from .vm import PIPE, VM, Process, Result

__version__ = "0.1.0"
__all__ = ["VM", "Policy", "Result", "Process", "PIPE", "FerroxError", "CommandError", "VMError", "ProtocolError"]
