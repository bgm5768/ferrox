//! (53단계) vsock: VM과 호스트가 네트워크 카드 없이 이야기하는 소켓(AF_VSOCK).
//! 주소는 (CID, 포트)예요. 호스트는 늘 CID 2, 이 VM의 CID는 장치가 알려 줘요.
//! 이 파일은 약속(규약)과 소켓이고, 장치(virtio 줄)는 virtio_vsock.rs가 다뤄요.

use alloc::sync::Arc;

/// 호스트의 CID
pub const CID_HOST: u32 = 2;
/// 호스트의 명령을 받는 포트와 커널 기록을 내보내는 포트(hostctl.rs). 커널만 써요.
pub const PORT_CONTROL: u32 = 1000;
pub const PORT_AUDIT: u32 = 1001;
/// 커널이 맡아 둔 포트: 사용자 프로그램은 root여도 묶을 수 없어요.
pub const RESERVED: core::ops::RangeInclusive<u32> = 1000..=1009;

/// 한 번 해 본 결과
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Io {
    /// n바이트 옮겼어요(받기에서 0이면 상대가 보내기를 닫았어요 = 파일 끝)
    Done(usize),
    /// 지금은 할 수 없어요(받을 것이 없거나, 상대가 받을 자리(credit)·보내기 줄이 없어요)
    WouldBlock,
    /// 연결이 끊겼어요
    Closed,
}

/// 연결 하나
pub struct Conn {
    pub id: u64,
}

impl Conn {
    /// 기다리기/깨우기 번호(파이프와 같은 번호 공간)
    pub fn wait_id(&self) -> u64 {
        self.id
    }
    /// 상대의 (CID, 포트)
    pub fn peer(&self) -> (u32, u32) {
        (0, 0)
    }
    pub fn try_recv(&self, _buf: &mut [u8]) -> Io {
        Io::Closed
    }
    /// 넣을 수 있는 만큼 보내요(일부만 보냈으면 그 수).
    pub fn try_send(&self, _data: &[u8]) -> Io {
        Io::Closed
    }
    /// 더 보낼 것이 없다고 알려요(상대는 파일 끝을 봐요). 받기는 계속돼요.
    pub fn shutdown_send(&self) {}
    /// 연결을 닫아요. 이미 보낸 것은 상대에게 가요.
    pub fn close(&self) {}
    /// 상대가 연결을 끊었나요(RST, 또는 양쪽 모두 닫음)? 보내기만 닫은 것은 아니에요.
    pub fn hung_up(&self) -> bool {
        true
    }
}

/// 커널이 직접 기다리는 포트
pub struct KListener {
    pub port: u32,
}

/// 커널 안에서 예약 포트를 열어요. 장치가 없으면 None.
pub fn kernel_listen(_port: u32, _backlog: usize) -> Option<Arc<KListener>> {
    None
}

impl KListener {
    /// 다음 연결을 기다려요(커널 태스크만). 상대는 언제나 호스트(CID 2)예요.
    pub fn accept(&self) -> Arc<Conn> {
        loop {
            crate::scheduler::sleep(100);
        }
    }
}

/// vsock 장치가 있나요?
pub fn present() -> bool {
    false
}

/// 부팅 때: 장치를 찾아요(PCI와 명령줄의 virtio-mmio). 찾으면 true.
pub fn probe(_pci: &[crate::pci::Device]) -> bool {
    false
}

/// 스케줄러와 CPU들이 준비된 뒤: 인터럽트를 켜고 받기 태스크를 띄워요.
pub fn start() {}
