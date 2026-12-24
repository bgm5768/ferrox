"""(53단계) SDK가 내는 예외. 모두 FerroxError예요."""


class FerroxError(Exception):
    """SDK에서 난 모든 문제의 부모예요."""


class CommandError(FerroxError):
    """명령이 시작되지도 못했어요(게스트 커널이 ERROR로 답했어요).

    kind: no-such-user, policy, not-found, denied, bad-request, busy, exec
    """

    def __init__(self, kind, errno, message):
        super().__init__("%s: %s" % (kind, message) if message else kind)
        self.kind = kind
        self.errno = errno
        self.message = message


class VMError(FerroxError):
    """VM이 켜지지 않았거나, 꺼졌거나, 답하지 않아요. console에 시리얼 콘솔의 끝부분이 있어요(게스트가 쓴 글이라 믿지 마세요)."""

    def __init__(self, message, console=""):
        super().__init__(message)
        self.console = console


class ProtocolError(VMError):
    """게스트가 약속과 다른 것을 보냈어요. 연결을 끊었어요."""
