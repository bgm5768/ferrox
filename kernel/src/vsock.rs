//! (53단계) vsock: VM과 호스트가 네트워크 카드 없이 이야기하는 소켓(AF_VSOCK).
//! 주소는 (CID, 포트)예요. 호스트는 늘 CID 2, 이 VM의 CID는 장치가 알려 줘요.
//! 이 파일은 약속(규약)과 소켓이고, 장치(virtio 줄)는 virtio_vsock.rs가 다뤄요.
//!
//! 누가 무엇을 할 수 있나요(가장 중요한 부분이에요)
//!   - 포트 1000~1009는 커널 몫이에요. 사용자 프로그램은 root여도 bind/listen이 EACCES예요. 자동 포트는 1024부터라
//!     이 포트가 나올 수 없어요. 그래서 VM 안의 누구도 호스트의 명령 통로(hostctl.rs) 흉내를 낼 수 없어요.
//!   - 1024보다 작은 다른 포트에 bind하려면 root(euid 0)여야 해요.
//!   - 루프백이 없어요. 접속할 수 있는 곳은 호스트(CID 2)뿐이고, 자기 CID·1번(local)·0번은 ENODEV예요.
//!     받는 패킷도 장치를 거쳐 온, 보낸 곳이 CID 2이고 받는 곳이 내 CID인 것만 봐요. 그래서 VM 안의 프로그램은
//!     1000번, 1001번에 닿을 수 없어요.
//!   - 정책(38단계) 안의 프로그램은 connect, listen, 포트를 정한 bind가 모두 막혀요(op "vsock").
//!   - 사용자 연결과 커널 연결은 자리(연결 수, 보내기 줄)를 따로 세요. 사용자 프로그램이 자리를 다 써도 호스트
//!     통로는 막히지 않아요.
//!
//! 약속: 패킷마다 44바이트 머리가 있어요(REQUEST, RESPONSE, RST, SHUTDOWN, RW, CREDIT_UPDATE, CREDIT_REQUEST).
//! credit: 받는 쪽이 "버퍼 크기(buf_alloc)"와 "지금까지 꺼내 간 바이트 수(fwd_cnt)"를 머리마다 적어 줘요. 보내는
//! 쪽은 (보낸 수 - fwd_cnt)가 buf_alloc을 넘지 않게만 보내요. 수들은 32비트를 넘으면 0으로 돌아가서 모두
//! wrapping 계산이에요. 상대가 이 약속을 어기면 RST로 끊어요.
//!
//! 닫기: 보낸 데이터는 장치 줄(먼저 들어간 것이 먼저 나가요)에 이미 있으니, 그 뒤에 SHUTDOWN을 넣으면 데이터가
//! 다 간 다음에 닫혀요. 상대의 RST를 8초까지 기다리고(리눅스와 같아요), 안 오면 우리가 RST를 보내고 잊어요.
//!
//! 락 순서(바깥 → 안): 소켓(vsock) → 연결 표(vsock-table) → 연결 하나(vsock-conn) → 장치(vsock-dev).
//! 깨우기(스케줄러)와 장치 두드리기는 이 락들을 모두 놓은 뒤에 해요. 사용자 메모리도 락 없이만 확인해요
//! (확인하다 큰 커널 잠금을 잡을 수 있거든요).

use crate::lock::{IrqLock, LockClass};
use crate::scheduler;
use crate::syscall::{self, SysError, SysResult};
use crate::virtio::Kick;
use crate::virtio_vsock::{self as dev, RxPacket, TxError, DATA, HDR};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

pub const AF_VSOCK: u16 = 40;
/// 호스트의 CID
pub const CID_HOST: u32 = 2;
/// VMADDR_CID_ANY, VMADDR_PORT_ANY
const ANY: u32 = u32::MAX;
/// 호스트의 명령을 받는 포트와 커널 기록을 내보내는 포트(hostctl.rs). 커널만 써요.
pub const PORT_CONTROL: u32 = 1000;
pub const PORT_AUDIT: u32 = 1001;
/// 커널이 맡아 둔 포트: 사용자 프로그램은 root여도 묶을 수 없어요.
pub const RESERVED: core::ops::RangeInclusive<u32> = 1000..=1009;
/// 이보다 작은 포트는 root만, 자동으로 고르는 포트는 여기부터
const FIRST_FREE_PORT: u32 = 1024;

/// 연결 하나가 받아 둘 수 있는 바이트 수(상대에게 알려 주는 buf_alloc). 메모리는 데이터가 올 때만 잡아요.
const BUF_ALLOC: u32 = 64 * 1024;
/// 메모리가 적은 VM에서 약속한 버퍼가 PROMISE_MAX에 닿은 뒤에 생긴 사용자 연결이 받는 크기
const SMALL_ALLOC: u32 = 4 * 1024;
/// 동시에 살아 있을 수 있는 연결 수: 사용자 프로그램 모두, 커널(hostctl)
const MAX_USER_CONNS: usize = 512;
const MAX_KERNEL_CONNS: usize = 64;
/// 빈 프레임이 이보다 적으면 사용자 연결의 받기 버퍼를 더 늘리지 않아요(1 MiB)
const LOW_FRAMES: usize = 256;
/// 보낼 자리가 없어서 미뤄 둔 RST의 최대 수(넘으면 버려요. 상대는 시간 제한으로 알아요)
const MAX_STRAY: usize = 256;
const HZ: u64 = crate::pic::TIMER_HZ as u64;
/// connect를 기다리는 시간(리눅스 VSOCK_DEFAULT_CONNECT_TIMEOUT), 닫을 때 RST를 기다리는 시간(VSOCK_CLOSE_TIMEOUT)
const CONNECT_TICKS: u64 = 2 * HZ;
const CLOSE_TICKS: u64 = 8 * HZ;

const TYPE_STREAM: u16 = 1;
const OP_REQUEST: u16 = 1;
const OP_RESPONSE: u16 = 2;
const OP_RST: u16 = 3;
const OP_SHUTDOWN: u16 = 4;
const OP_RW: u16 = 5;
const OP_CREDIT_UPDATE: u16 = 6;
const OP_CREDIT_REQUEST: u16 = 7;
/// SHUTDOWN의 표시: 더 받지 않아요, 더 보내지 않아요
const SHUT_RCV: u32 = 1;
const SHUT_SEND: u32 = 2;

pub static SOCK_CLASS: LockClass = LockClass::new("vsock", crate::lock::rank::VSOCK);
pub static TABLE_CLASS: LockClass = LockClass::new("vsock-table", crate::lock::rank::VSOCK_TABLE);
pub static CONN_CLASS: LockClass = LockClass::new("vsock-conn", crate::lock::rank::VSOCK_CONN);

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

fn now() -> u64 {
    crate::interrupts::TICKS.load(Ordering::Relaxed)
}

fn wake(id: u64) {
    scheduler::wake_pipe_waiters(id);
}

// ---------------------------------------------------------------------------
// 패킷 머리(44바이트, 작은 끝)
// ---------------------------------------------------------------------------

struct Pkt {
    src_cid: u64,
    dst_cid: u64,
    src_port: u32,
    dst_port: u32,
    len: u32,
    ty: u16,
    op: u16,
    flags: u32,
    buf_alloc: u32,
    fwd_cnt: u32,
}

impl Pkt {
    fn parse(b: &[u8; HDR]) -> Pkt {
        let w = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let q = |i: usize| w(i) as u64 | (w(i + 4) as u64) << 32;
        Pkt {
            src_cid: q(0),
            dst_cid: q(8),
            src_port: w(16),
            dst_port: w(20),
            len: w(24),
            ty: w(28) as u16,
            op: (w(28) >> 16) as u16,
            flags: w(32),
            buf_alloc: w(36),
            fwd_cnt: w(40),
        }
    }
}

/// 보낼 머리. 보내는 곳은 언제나 (내 CID, 내 포트), 받는 곳은 언제나 호스트(CID 2)예요.
fn header((local, peer): Key, ty: u16, op: u16, flags: u32, len: usize, alloc: u32, fwd_cnt: u32) -> [u8; HDR] {
    let mut b = [0u8; HDR];
    b[0..8].copy_from_slice(&(CID.load(Ordering::Relaxed) as u64).to_le_bytes());
    b[8..16].copy_from_slice(&(CID_HOST as u64).to_le_bytes());
    b[16..20].copy_from_slice(&local.to_le_bytes());
    b[20..24].copy_from_slice(&peer.to_le_bytes());
    b[24..28].copy_from_slice(&(len as u32).to_le_bytes());
    b[28..30].copy_from_slice(&ty.to_le_bytes());
    b[30..32].copy_from_slice(&op.to_le_bytes());
    b[32..36].copy_from_slice(&flags.to_le_bytes());
    b[36..40].copy_from_slice(&alloc.to_le_bytes());
    b[40..44].copy_from_slice(&fwd_cnt.to_le_bytes());
    b
}

// ---------------------------------------------------------------------------
// 연결 하나
// ---------------------------------------------------------------------------

/// 연결을 가리키는 열쇠: (내 포트, 상대 포트). 상대 CID는 언제나 2라서 넣지 않아요.
type Key = (u32, u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// REQUEST를 보내고 답을 기다려요
    Connecting,
    Open,
    /// 우리가 닫았어요. 상대의 RST를 기다려요.
    Closing,
    /// 끝났어요(표에서도 빠져요). 이미 받아 둔 데이터는 읽을 수 있어요.
    Dead,
}

// 보낼 자리가 없어서 미뤄 둔 제어 패킷(낮은 비트부터 보내요)
const P_REQUEST: u8 = 1;
const P_RESPONSE: u8 = 2;
const P_ASK: u8 = 4;
const P_CREDIT: u8 = 8;
const P_SHUT: u8 = 16;

struct St {
    phase: Phase,
    /// 받았지만 아직 꺼내 가지 않은 바이트
    rx: VecDeque<u8>,
    /// 지금까지 꺼내 간 바이트 수, 그중 상대에게 마지막으로 알린 값
    fwd_cnt: u32,
    last_fwd: u32,
    /// 지금까지 보낸 바이트 수, 상대가 알려 준 버퍼 크기와 꺼내 간 수
    tx_cnt: u32,
    peer_alloc: u32,
    peer_fwd: u32,
    /// credit이 없어서 기다리는 쪽이 있어요 / CREDIT_REQUEST를 이미 보냈어요
    want_credit: bool,
    asked: bool,
    /// 상대가 SHUTDOWN으로 알린 것
    peer_no_recv: bool,
    peer_no_send: bool,
    /// 우리가 닫은 쪽
    no_recv: bool,
    no_send: bool,
    /// connect가 실패한 까닭
    error: Option<SysError>,
    /// Connecting, Closing의 마감 시각(틱, 0이면 없음)
    deadline: u64,
    pend: u8,
}

impl St {
    /// 지금 더 보낼 수 있는 바이트 수. 상대가 엉뚱한 fwd_cnt를 줘도 0이 될 뿐이에요.
    fn credit(&self) -> usize {
        self.peer_alloc.saturating_sub(self.tx_cnt.wrapping_sub(self.peer_fwd)) as usize
    }

    fn die(&mut self) {
        self.phase = Phase::Dead;
        self.pend = 0;
        self.deadline = 0;
    }
}

/// 연결 하나
pub struct Conn {
    pub id: u64,
    key: Key,
    /// hostctl의 연결인가요? (자리를 따로 세고, 보내기 줄의 남겨 둔 자리도 써요)
    kernel: bool,
    /// 상대에게 약속한 받기 버퍼 크기(buf_alloc)
    alloc: u32,
    st: IrqLock<St>,
}

/// 사용자 연결들에게 약속한 받기 버퍼의 합과 그 한도(바이트). 한도는 켤 때 빈 메모리의 1/4이에요.
/// 사용자 프로그램이 연결을 잔뜩 열고 읽지 않아도 커널 메모리를 이보다 많이 쓰게 만들 수 없어요.
static PROMISED: AtomicUsize = AtomicUsize::new(0);
static PROMISE_MAX: AtomicUsize = AtomicUsize::new(0);

impl Drop for Conn {
    fn drop(&mut self) {
        if !self.kernel {
            PROMISED.fetch_sub(self.alloc as usize, Ordering::Relaxed);
        }
    }
}

impl Conn {
    fn new(key: Key, kernel: bool, phase: Phase, peer_alloc: u32, peer_fwd: u32) -> Arc<Conn> {
        let mut alloc = BUF_ALLOC;
        if !kernel {
            let before = PROMISED.fetch_add(BUF_ALLOC as usize, Ordering::Relaxed);
            if before + BUF_ALLOC as usize > PROMISE_MAX.load(Ordering::Relaxed) {
                PROMISED.fetch_sub((BUF_ALLOC - SMALL_ALLOC) as usize, Ordering::Relaxed);
                alloc = SMALL_ALLOC;
            }
        }
        Arc::new(Conn {
            id: crate::pipe::new_wait_id(),
            key,
            kernel,
            alloc,
            st: IrqLock::named(&CONN_CLASS, St {
                phase,
                rx: VecDeque::new(),
                fwd_cnt: 0,
                last_fwd: 0,
                tx_cnt: 0,
                peer_alloc,
                peer_fwd,
                want_credit: false,
                asked: false,
                peer_no_recv: false,
                peer_no_send: false,
                no_recv: false,
                no_send: false,
                error: None,
                deadline: 0,
                pend: 0,
            }),
        })
    }

    /// 기다리기/깨우기 번호(파이프와 같은 번호 공간)
    pub fn wait_id(&self) -> u64 {
        self.id
    }

    /// 상대의 (CID, 포트)
    pub fn peer(&self) -> (u32, u32) {
        (CID_HOST, self.key.1)
    }

    /// 패킷 하나를 장치 줄에 올려요(연결 락을 쥔 채로). 데이터 패킷이면 보낸 수를 더해요.
    fn emit(&self, st: &mut St, op: u16, flags: u32, data: &[u8], kick: &mut Option<Kick>) -> Result<(), TxError> {
        let h = header(self.key, TYPE_STREAM, op, flags, data.len(), self.alloc, st.fwd_cnt);
        if let Some(k) = dev::send(&h, data, self.kernel || data.is_empty())? {
            *kick = Some(k);
        }
        // 어느 패킷이든 머리에 fwd_cnt가 실려요.
        st.last_fwd = st.fwd_cnt;
        st.tx_cnt = st.tx_cnt.wrapping_add(data.len() as u32);
        Ok(())
    }

    /// 미뤄 둔 제어 패킷을 보내요. 다 보냈으면 true. 자리가 없으면 vsock 태스크가 나중에 이어서 해요.
    fn flush(&self, st: &mut St, kick: &mut Option<Kick>) -> bool {
        while st.pend != 0 {
            let bit = st.pend & st.pend.wrapping_neg();
            let (op, flags) = match bit {
                P_REQUEST => (OP_REQUEST, 0),
                P_RESPONSE => (OP_RESPONSE, 0),
                P_ASK => (OP_CREDIT_REQUEST, 0),
                P_CREDIT => (OP_CREDIT_UPDATE, 0),
                _ => (OP_SHUTDOWN, if st.no_recv { SHUT_RCV } else { 0 } | if st.no_send { SHUT_SEND } else { 0 }),
            };
            match self.emit(st, op, flags, &[], kick) {
                Ok(()) => st.pend &= !bit,
                Err(why) => {
                    if !dev::wait_tx(TASK_WAITER, true, why) {
                        return false;
                    }
                }
            }
        }
        true
    }

    pub fn try_recv(&self, buf: &mut [u8]) -> Io {
        self.take(buf, false)
    }

    fn take(&self, buf: &mut [u8], peek: bool) -> Io {
        let mut kick = None;
        let r = {
            let mut st = self.st.lock();
            if buf.is_empty() || st.no_recv {
                Io::Done(0)
            } else if !st.rx.is_empty() {
                let n = buf.len().min(st.rx.len());
                let (a, b) = st.rx.as_slices();
                let k = n.min(a.len());
                buf[..k].copy_from_slice(&a[..k]);
                buf[k..n].copy_from_slice(&b[..n - k]);
                if !peek {
                    st.rx.drain(..n);
                    self.consumed(&mut st, n, &mut kick);
                }
                Io::Done(n)
            } else if st.peer_no_send {
                Io::Done(0)
            } else if st.phase == Phase::Dead {
                Io::Closed
            } else {
                Io::WouldBlock
            }
        };
        if let Some(k) = kick {
            k.send();
        }
        r
    }

    /// n바이트를 꺼내 갔어요(또는 버렸어요). 버퍼의 1/4만큼 꺼냈으면 상대에게 자리가 났다고 알려요.
    fn consumed(&self, st: &mut St, n: usize, kick: &mut Option<Kick>) {
        st.fwd_cnt = st.fwd_cnt.wrapping_add(n as u32);
        if st.phase == Phase::Open && st.fwd_cnt.wrapping_sub(st.last_fwd) >= self.alloc / 4 {
            st.pend |= P_CREDIT;
            self.flush(st, kick);
        }
    }

    /// 넣을 수 있는 만큼 보내요(일부만 보냈으면 그 수).
    pub fn try_send(&self, data: &[u8]) -> Io {
        let mut kick = None;
        let mut sent = 0;
        let end = {
            let mut st = self.st.lock();
            loop {
                if sent == data.len() {
                    break Io::Done(sent);
                }
                if st.phase == Phase::Connecting {
                    break Io::WouldBlock;
                }
                if st.phase != Phase::Open || st.no_send || st.peer_no_recv {
                    break Io::Closed;
                }
                // 미뤄 둔 제어 패킷(특히 RESPONSE)이 데이터보다 먼저예요.
                if !self.flush(&mut st, &mut kick) {
                    dev::wait_tx(self.id, self.kernel, TxError::NoMemory);
                    break Io::WouldBlock;
                }
                let n = st.credit().min(data.len() - sent).min(DATA);
                if n == 0 {
                    st.want_credit = true;
                    if sent == 0 && !st.asked {
                        // 상대가 자리를 알리는 것을 잊었을 수도 있으니 한 번 물어봐요.
                        st.asked = true;
                        st.pend |= P_ASK;
                        self.flush(&mut st, &mut kick);
                    }
                    break Io::WouldBlock;
                }
                match self.emit(&mut st, OP_RW, 0, &data[sent..sent + n], &mut kick) {
                    Ok(()) => sent += n,
                    Err(why) => {
                        if !dev::wait_tx(self.id, self.kernel, why) {
                            break Io::WouldBlock;
                        }
                    }
                }
            }
        };
        if let Some(k) = kick {
            k.send();
        }
        if sent > 0 { Io::Done(sent) } else { end }
    }

    /// 더 보낼 것이 없다고 알려요(상대는 파일 끝을 봐요). 받기는 계속돼요.
    pub fn shutdown_send(&self) {
        self.shut(false, true);
    }

    fn shut(&self, recv: bool, send: bool) {
        let mut kick = None;
        let mut left = VecDeque::new();
        {
            let mut st = self.st.lock();
            st.no_recv |= recv;
            st.no_send |= send;
            if recv {
                // 남은 것은 아무도 읽지 않아요. 상대가 막혀 있지 않게 꺼내 간 것으로 쳐요.
                left = core::mem::take(&mut st.rx);
                self.consumed(&mut st, left.len(), &mut kick);
            }
            if st.phase == Phase::Open {
                st.pend |= P_SHUT;
                self.flush(&mut st, &mut kick);
            }
        }
        drop(left); // 큰 버퍼는 락 밖에서 돌려줘요.
        if let Some(k) = kick {
            k.send();
        }
        wake(self.id);
    }

    /// 연결을 닫아요. 이미 보낸 것은 상대에게 가요. 잠들지 않아요(나머지는 vsock 태스크가 해요).
    /// 커널 연결(KListener::accept)은 다 쓰면 꼭 불러야 해요. Arc를 버리기만 하면 표에 남아요.
    pub fn close(&self) {
        let mut kick = None;
        let left;
        let abort = {
            let mut st = self.st.lock();
            st.no_recv = true;
            st.no_send = true;
            left = core::mem::take(&mut st.rx);
            match st.phase {
                Phase::Open => {
                    st.phase = Phase::Closing;
                    st.deadline = now() + CLOSE_TICKS;
                    note_deadline(st.deadline);
                    st.pend |= P_SHUT;
                    self.flush(&mut st, &mut kick);
                    false
                }
                Phase::Connecting => {
                    st.die();
                    true
                }
                Phase::Closing | Phase::Dead => false,
            }
        };
        drop(left);
        if abort {
            detach(self);
            send_rst(self.key, TYPE_STREAM, &mut kick);
        }
        if let Some(k) = kick {
            k.send();
        }
        wake(self.id);
    }

    /// 곧바로 끊어요(RST).
    fn abort(&self) {
        let mut kick = None;
        let was = {
            let mut st = self.st.lock();
            let was = st.phase;
            st.die();
            was
        };
        if was != Phase::Dead {
            detach(self);
            send_rst(self.key, TYPE_STREAM, &mut kick);
        }
        if let Some(k) = kick {
            k.send();
        }
        wake(self.id);
    }

    /// 상대가 연결을 끊었나요(RST, 또는 양쪽 모두 닫음)? 보내기만 닫은 것은 아니에요.
    pub fn hung_up(&self) -> bool {
        self.st.lock().phase == Phase::Dead
    }

    /// connect의 결과: 아직이면 None
    fn connected(&self) -> Option<Result<(), SysError>> {
        let st = self.st.lock();
        match (st.error, st.phase) {
            (Some(e), _) => Some(Err(e)),
            (None, Phase::Connecting) => None,
            _ => Some(Ok(())),
        }
    }

    /// 장치에서 온 패킷 하나(vsock 태스크가 불러요). false면 이 연결은 이미 없는 셈이라 부른 쪽이 처음 보는
    /// 패킷처럼 다뤄요.
    fn receive(&self, p: &Pkt, raw: &RxPacket, out: &mut Out) -> bool {
        let mut rst = false;
        let mut known = true;
        let died = {
            let mut st = self.st.lock();
            if st.phase == Phase::Dead {
                return false;
            }
            st.peer_alloc = p.buf_alloc;
            st.peer_fwd = p.fwd_cnt;
            st.asked = false;
            if st.want_credit && st.credit() > 0 {
                st.want_credit = false;
                out.wake(self.id);
            }
            match (st.phase, p.op) {
                (phase, OP_RST) => {
                    if phase == Phase::Connecting {
                        st.error = Some(SysError::ConnReset); // 리눅스 vsock도 거절을 ECONNRESET으로 알려요.
                    }
                    st.die();
                }
                // 상대가 이 연결을 잊고(호스트 쪽 프로그램이 다시 떴어요) 같은 포트로 새로 시작해요.
                (Phase::Open | Phase::Closing, OP_REQUEST) => {
                    st.die();
                    known = false;
                }
                (Phase::Connecting, OP_RESPONSE) => {
                    st.phase = Phase::Open;
                    st.deadline = 0;
                    out.wake(self.id);
                }
                (Phase::Connecting, _) => {
                    st.error = Some(SysError::ConnReset);
                    st.die();
                    rst = true;
                }
                (Phase::Open, OP_RW) => {
                    if self.store(&mut st, p.len as usize, raw, out) {
                        out.wake(self.id);
                    } else {
                        st.die();
                        rst = true;
                    }
                }
                (Phase::Open | Phase::Closing, OP_SHUTDOWN) => {
                    st.peer_no_recv |= p.flags & SHUT_RCV != 0;
                    st.peer_no_send |= p.flags & SHUT_SEND != 0;
                    if st.peer_no_recv && st.peer_no_send {
                        // 더 오갈 것이 없어요. RST로 답하면 양쪽이 이 연결을 잊어요.
                        st.die();
                        rst = true;
                    }
                    out.wake(self.id);
                }
                (Phase::Open, OP_CREDIT_REQUEST) => {
                    st.pend |= P_CREDIT;
                    self.flush(&mut st, &mut out.kick);
                }
                (Phase::Open, OP_CREDIT_UPDATE) => {}
                // 닫는 중에 늦게 온 것들은 버려요.
                (Phase::Closing, _) => {}
                // RESPONSE가 또 왔거나 모르는 종류: 약속을 어겼어요.
                (Phase::Open, _) => {
                    st.die();
                    rst = true;
                }
                (Phase::Dead, _) => {}
            }
            st.phase == Phase::Dead
        };
        if died {
            detach(self);
            if rst {
                send_rst(self.key, TYPE_STREAM, &mut out.kick);
            }
            out.wake(self.id);
        }
        known
    }

    /// 데이터 n바이트를 받아 둬요. 상대가 약속을 어겼거나 메모리가 없으면 false(끊어요).
    fn store(&self, st: &mut St, n: usize, raw: &RxPacket, out: &mut Out) -> bool {
        // 머리의 길이가 진짜 온 길이보다 크거나, 보내기를 닫은 뒤에 보냈거나, 알려 준 자리보다 많이 보냈어요.
        if n > raw.len || st.peer_no_send || st.rx.len() + n > self.alloc as usize {
            return false;
        }
        if st.no_recv {
            self.consumed(st, n, &mut out.kick);
            return true;
        }
        let need = st.rx.len() + n;
        if need > st.rx.capacity() {
            // 두 배씩, 약속한 크기까지만 늘려요. 빈 메모리가 바닥이면 커널 힙의 마지막 몫을 쓰지 않고 이 연결을 끊어요.
            let want = need.next_power_of_two().min(self.alloc as usize);
            if !self.kernel && crate::memory::free_frames() < LOW_FRAMES || st.rx.try_reserve_exact(want - st.rx.len()).is_err() {
                return false;
            }
        }
        raw.append_to(&mut st.rx, n);
        true
    }
}

// ---------------------------------------------------------------------------
// 연결 표와 기다리는 소켓들
// ---------------------------------------------------------------------------

struct Pending {
    conns: VecDeque<Arc<Conn>>,
    backlog: usize,
    closed: bool,
}

/// listen 중인 포트 하나(사용자 소켓이나 커널)
struct Listener {
    id: u64,
    port: u32,
    kernel: bool,
    q: IrqLock<Pending>,
}

impl Listener {
    fn new(port: u32, kernel: bool, backlog: usize) -> Arc<Listener> {
        let q = Pending { conns: VecDeque::new(), backlog, closed: false };
        Arc::new(Listener { id: crate::pipe::new_wait_id(), port, kernel, q: IrqLock::named(&CONN_CLASS, q) })
    }

    /// 더 받지 않아요. 아직 accept하지 않은 연결은 끊어요.
    fn close(self: &Arc<Self>) {
        {
            let mut t = TABLE.lock();
            if t.listeners.get(&self.port).is_some_and(|l| Arc::ptr_eq(l, self)) {
                t.listeners.remove(&self.port);
            }
        }
        let left = {
            let mut q = self.q.lock();
            q.closed = true;
            core::mem::take(&mut q.conns)
        };
        for c in left {
            c.abort();
        }
        wake(self.id);
    }
}

struct Table {
    conns: BTreeMap<Key, Arc<Conn>>,
    listeners: BTreeMap<u32, Arc<Listener>>,
    /// 사용자 소켓이 묶은 포트들(소켓을 닫으면 빠져요)
    bound: BTreeSet<u32>,
    user_conns: usize,
    kernel_conns: usize,
}

static TABLE: IrqLock<Table> = IrqLock::named(&TABLE_CLASS, Table {
    conns: BTreeMap::new(),
    listeners: BTreeMap::new(),
    bound: BTreeSet::new(),
    user_conns: 0,
    kernel_conns: 0,
});

/// 이 VM의 CID(장치가 없으면 0)
static CID: AtomicU32 = AtomicU32::new(0);
static PRESENT: AtomicBool = AtomicBool::new(false);
/// vsock 태스크 번호, 그리고 "보낼 자리가 나면 깨워 주세요" 표에서 이 태스크를 가리키는 번호
static TASK: AtomicU64 = AtomicU64::new(0);
const TASK_WAITER: u64 = 0;
/// 가장 이른 마감 시각(틱). 이 전에는 연결들을 훑지 않아요.
static NEXT_DEADLINE: AtomicU64 = AtomicU64::new(u64::MAX);
static KERNEL_LISTENERS: AtomicUsize = AtomicUsize::new(0);
/// 보낼 자리가 없어서 미뤄 둔 RST들
static STRAY: IrqLock<VecDeque<[u8; HDR]>> = IrqLock::named(&CONN_CLASS, VecDeque::new());
/// 내 것이 아니거나 말이 안 돼서 버린 패킷 수, 우리가 보낸 RST 수
static DROPPED: AtomicU64 = AtomicU64::new(0);
static RSTS: AtomicU64 = AtomicU64::new(0);

fn note_deadline(tick: u64) {
    NEXT_DEADLINE.fetch_min(tick, Ordering::SeqCst);
}

fn wake_task() {
    scheduler::wake_nic_waiter(TASK.load(Ordering::Relaxed));
}

impl Table {
    /// 새 연결의 자리를 잡아요. 자리가 없으면 NoMemory, 같은 열쇠가 있으면 AddrInUse.
    fn insert(&mut self, c: &Arc<Conn>) -> Result<(), SysError> {
        if self.conns.contains_key(&c.key) {
            return Err(SysError::AddrInUse);
        }
        let (count, max) = if c.kernel { (&mut self.kernel_conns, MAX_KERNEL_CONNS) } else { (&mut self.user_conns, MAX_USER_CONNS) };
        if *count >= max {
            return Err(SysError::NoMemory);
        }
        *count += 1;
        self.conns.insert(c.key, c.clone());
        Ok(())
    }

    /// 쓰지 않는 포트 하나를 골라 묶어요(1024부터라 예약 포트는 나올 수 없어요).
    fn autobind(&mut self) -> Result<u32, SysError> {
        for _ in 0..256 {
            let span = (ANY - FIRST_FREE_PORT) as u64; // ANY 자신은 빼요
            let port = FIRST_FREE_PORT + (crate::random::next() % span) as u32;
            if !RESERVED.contains(&port) && !self.listeners.contains_key(&port) && self.bound.insert(port) {
                return Ok(port);
            }
        }
        Err(SysError::AddrInUse)
    }
}

/// 끝난 연결을 표에서 빼요(여러 번 불러도 돼요).
fn detach(c: &Conn) {
    let gone = {
        let mut t = TABLE.lock();
        if t.conns.get(&c.key).is_some_and(|x| x.id == c.id) {
            if c.kernel {
                t.kernel_conns -= 1;
            } else {
                t.user_conns -= 1;
            }
            t.conns.remove(&c.key)
        } else {
            None
        }
    };
    drop(gone); // 락 밖에서 버려요.
}

/// 연결 없이 RST를 보내요. 자리가 없으면 미뤄 둬요.
fn send_rst(key: Key, ty: u16, kick: &mut Option<Kick>) {
    RSTS.fetch_add(1, Ordering::Relaxed);
    let h = header(key, ty, OP_RST, 0, 0, 0, 0);
    let mut stray = STRAY.lock();
    if stray.is_empty() {
        if let Ok(k) = dev::send(&h, &[], true) {
            if k.is_some() {
                *kick = k;
            }
            return;
        }
    }
    if stray.len() < MAX_STRAY {
        stray.push_back(h);
        dev::wait_tx(TASK_WAITER, true, TxError::NoMemory);
    }
}

fn flush_stray(kick: &mut Option<Kick>) {
    let mut stray = STRAY.lock();
    while let Some(h) = stray.front() {
        match dev::send(h, &[], true) {
            Ok(k) => {
                if k.is_some() {
                    *kick = k;
                }
                stray.pop_front();
            }
            Err(why) => {
                if !dev::wait_tx(TASK_WAITER, true, why) {
                    return;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 커널이 직접 기다리는 포트
// ---------------------------------------------------------------------------

/// 커널이 직접 기다리는 포트
pub struct KListener {
    pub port: u32,
    inner: Arc<Listener>,
}

/// 커널 안에서 예약 포트를 열어요. 장치가 없으면 None.
pub fn kernel_listen(port: u32, backlog: usize) -> Option<Arc<KListener>> {
    if !present() || !RESERVED.contains(&port) {
        return None;
    }
    let l = Listener::new(port, true, backlog.clamp(1, MAX_KERNEL_CONNS));
    {
        let mut t = TABLE.lock();
        if t.listeners.contains_key(&port) {
            return None;
        }
        t.listeners.insert(port, l.clone());
    }
    KERNEL_LISTENERS.fetch_add(1, Ordering::Relaxed);
    wake_task();
    Some(Arc::new(KListener { port, inner: l }))
}

impl KListener {
    /// 다음 연결을 기다려요(커널 태스크만). 상대는 언제나 호스트(CID 2)예요.
    pub fn accept(&self) -> Arc<Conn> {
        loop {
            let seq = scheduler::poll_seq();
            let next = self.inner.q.lock().conns.pop_front();
            if let Some(c) = next {
                return c;
            }
            scheduler::wait_for_pipe(self.inner.id, seq);
        }
    }
}

// ---------------------------------------------------------------------------
// 장치에서 온 패킷 다루기(vsock 태스크)
// ---------------------------------------------------------------------------

/// 락을 놓은 뒤 할 일: 장치 두드리기와 깨울 번호들
struct Out {
    kick: Option<Kick>,
    wakes: Vec<u64>,
}

impl Out {
    fn wake(&mut self, id: u64) {
        if self.wakes.last() != Some(&id) {
            self.wakes.push(id);
        }
    }

    fn finish(&mut self) {
        if let Some(k) = self.kick.take() {
            k.send();
        }
        self.wakes.sort_unstable();
        self.wakes.dedup();
        for id in self.wakes.drain(..) {
            wake(id);
        }
    }
}

fn handle(raw: &RxPacket, out: &mut Out) {
    let p = Pkt::parse(&raw.hdr);
    // 받는 곳이 나, 보낸 곳이 호스트인 것만. 나머지는 답도 하지 않아요(커널 포트의 상대가 언제나 호스트라는 약속이
    // 여기서 지켜져요).
    if p.dst_cid != CID.load(Ordering::Relaxed) as u64 || p.src_cid != CID_HOST as u64 {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let key = (p.dst_port, p.src_port);
    if p.ty != TYPE_STREAM {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        if p.op != OP_RST {
            send_rst(key, p.ty, &mut out.kick);
        }
        return;
    }
    let conn = TABLE.lock().conns.get(&key).cloned();
    if conn.is_some_and(|c| c.receive(&p, raw, out)) {
        return;
    }
    match p.op {
        OP_REQUEST => {
            if !incoming(key, &p, out) {
                send_rst(key, TYPE_STREAM, &mut out.kick);
            }
        }
        OP_RST => {} // RST에는 답하지 않아요(서로 RST만 주고받게 돼요).
        _ => send_rst(key, TYPE_STREAM, &mut out.kick),
    }
}

/// 호스트가 접속해 왔어요. 받아 주면 true.
fn incoming(key: Key, p: &Pkt, out: &mut Out) -> bool {
    let Some(l) = TABLE.lock().listeners.get(&key.0).cloned() else { return false };
    // 예약 포트는 커널만, 나머지는 사용자 소켓만(bind에서 이미 막지만 여기서도 확인해요).
    if l.kernel != RESERVED.contains(&key.0) {
        return false;
    }
    {
        // 줄에 넣는 것은 이 태스크뿐이라, 지금 자리가 있으면 아래에서도 있어요.
        let q = l.q.lock();
        if q.closed || q.conns.len() >= q.backlog {
            return false;
        }
    }
    let conn = Conn::new(key, l.kernel, Phase::Open, p.buf_alloc, p.fwd_cnt);
    if TABLE.lock().insert(&conn).is_err() {
        return false;
    }
    {
        // accept한 쪽이 데이터를 보내기 전에 RESPONSE가 먼저 나가야 해요.
        let mut st = conn.st.lock();
        st.pend |= P_RESPONSE;
        conn.flush(&mut st, &mut out.kick);
    }
    let refused = {
        let mut q = l.q.lock();
        if q.closed {
            true
        } else {
            q.conns.push_back(conn.clone());
            false
        }
    };
    if refused {
        conn.abort();
    }
    out.wake(l.id);
    true
}

/// 마감 시각이 지난 연결을 정리해요: 답 없는 connect는 ETIMEDOUT, RST가 안 온 닫기는 우리가 RST.
fn expire(t: u64, out: &mut Out) {
    if t < NEXT_DEADLINE.load(Ordering::SeqCst) {
        return;
    }
    NEXT_DEADLINE.store(u64::MAX, Ordering::SeqCst);
    for c in all_conns() {
        let over = {
            let mut st = c.st.lock();
            if st.deadline == 0 {
                false
            } else if t < st.deadline {
                note_deadline(st.deadline);
                false
            } else {
                if st.phase == Phase::Connecting {
                    st.error = Some(SysError::TimedOut);
                }
                st.die();
                true
            }
        };
        if over {
            detach(&c);
            send_rst(c.key, TYPE_STREAM, &mut out.kick);
            out.wake(c.id);
        }
    }
}

fn all_conns() -> Vec<Arc<Conn>> {
    TABLE.lock().conns.values().cloned().collect()
}

/// VM을 옮기거나(스냅샷에서 다시 켜기) 장치가 연결을 잊었어요: CID를 다시 읽고 연결을 모두 끊어요.
/// 기다리는(listen) 소켓은 그대로 둬요.
fn transport_reset(out: &mut Out) {
    if let Some(cid) = dev::reread_cid() {
        CID.store(cid, Ordering::Relaxed);
    }
    let conns = all_conns();
    crate::serial_println!("[vsock] 장치가 통로를 새로 열었어요: CID {}, 연결 {}개를 끊어요", CID.load(Ordering::Relaxed), conns.len());
    for c in conns {
        {
            let mut st = c.st.lock();
            if st.phase == Phase::Connecting {
                st.error = Some(SysError::ConnReset);
            }
            st.die();
        }
        detach(&c);
        out.wake(c.id);
    }
}

/// vsock 커널 태스크: 받은 패킷, 보내기 줄에서 돌아온 자리, 마감 시각을 봐요.
/// 인터럽트는 이 태스크를 깨우기만 해요. 인터럽트를 잃어버려도 가끔(연결이 있으면 0.1초, 없으면 1초마다) 확인해서
/// 영영 멈추지 않아요. 인터럽트를 못 쓰는 기계에서는 틱마다 확인해요.
fn vsock_task(irq: usize) {
    // hostctl이 자기 포트를 열기 전에 온 접속을 거절하지 않게, 잠깐(최대 0.2초) 기다려요.
    let limit = now() + 20;
    while KERNEL_LISTENERS.load(Ordering::Relaxed) < 2 && now() < limit {
        scheduler::wait_for_nic(limit, || KERNEL_LISTENERS.load(Ordering::Relaxed) >= 2);
    }
    let mut out = Out { kick: None, wakes: Vec::new() };
    loop {
        dev::disarm();
        let mut worked = false;
        if dev::take_reset() {
            transport_reset(&mut out);
            worked = true;
        }
        for _ in 0..64 {
            let Some(p) = dev::rx_pop() else { break };
            handle(&p, &mut out);
            dev::rx_done(p);
            worked = true;
        }
        dev::rx_publish();
        for id in dev::take_tx_waiters() {
            if id != TASK_WAITER {
                out.wake(id);
                continue;
            }
            flush_stray(&mut out.kick);
            for c in all_conns() {
                let mut st = c.st.lock();
                c.flush(&mut st, &mut out.kick);
            }
        }
        expire(now(), &mut out);
        out.finish();
        if worked {
            continue;
        }
        let period = if irq == 0 {
            1
        } else if TABLE.lock().conns.is_empty() {
            HZ
        } else {
            HZ / 10
        };
        let until = (now() + period).min(NEXT_DEADLINE.load(Ordering::SeqCst));
        scheduler::wait_for_nic(until, dev::arm);
    }
}

/// 인터럽트 처리 함수(interrupts.rs)가 불러요.
pub fn on_interrupt() {
    dev::on_interrupt();
    wake_task();
}

/// vsock 장치가 있나요?
pub fn present() -> bool {
    PRESENT.load(Ordering::Relaxed)
}

/// 이 VM의 CID(장치가 없으면 0)
pub fn local_cid() -> u32 {
    CID.load(Ordering::Relaxed)
}

/// 부팅 때: 장치를 찾아요(PCI와 명령줄의 virtio-mmio). 찾으면 true.
pub fn probe(pci: &[crate::pci::Device]) -> bool {
    let Some(cid) = dev::probe(pci) else { return false };
    CID.store(cid, Ordering::Relaxed);
    PRESENT.store(true, Ordering::Release);
    true
}

/// 스케줄러와 CPU들이 준비된 뒤: 인터럽트를 켜고 받기 태스크를 띄워요.
pub fn start() {
    if !present() {
        return;
    }
    PROMISE_MAX.store(crate::memory::free_frames() * 4096 / 4, Ordering::Relaxed);
    let irq = dev::start_irq();
    match scheduler::spawn_kernel("vsock", vsock_task, irq as usize) {
        Some(id) => TASK.store(id, Ordering::Relaxed),
        None => {
            crate::serial_println!("[vsock] 태스크를 띄울 수 없어요. vsock을 끄고 계속해요");
            PRESENT.store(false, Ordering::Release);
        }
    }
}

/// /proc/net/vsock: 누가 어디와 이어져 있나(포트, 상태, 받아 둔 바이트)와 숫자들
pub fn proc_text(s: &mut String) {
    use core::fmt::Write;
    let _ = writeln!(s, "{:<10} {:<10} {:<10} {:>8}", "local", "peer", "state", "rx");
    if !present() {
        return;
    }
    let (conns, listeners, users, kernels) = {
        let t = TABLE.lock();
        (t.conns.values().cloned().collect::<Vec<_>>(), t.listeners.keys().copied().collect::<Vec<_>>(), t.user_conns, t.kernel_conns)
    };
    for port in &listeners {
        let _ = writeln!(s, "{:<10} {:<10} {:<10} {:>8}", port, "*", "listen", 0);
    }
    for c in conns {
        let (phase, rx) = {
            let st = c.st.lock();
            (st.phase, st.rx.len())
        };
        let state = match phase {
            Phase::Connecting => "connecting",
            Phase::Open => "open",
            Phase::Closing => "closing",
            Phase::Dead => "dead",
        };
        let _ = writeln!(s, "{:<10} {:<10} {:<10} {:>8}", c.key.0, c.key.1, state, rx);
    }
    let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
    let _ = writeln!(s, "cid {} user {} kernel {} listen {} bound {}", local_cid(), users, kernels, listeners.len(), TABLE.lock().bound.len());
    let _ = writeln!(s, "rx {} tx {} irq {} rst {} dropped {} bad {}",
        n(&dev::RX_PACKETS), n(&dev::TX_PACKETS), n(&dev::INTERRUPTS), n(&RSTS), n(&DROPPED), n(&dev::BAD_USED));
}

// ---------------------------------------------------------------------------
// 사용자 소켓(socket.rs가 AF_VSOCK 소켓이면 이리로 보내요)
// ---------------------------------------------------------------------------

enum Role {
    /// 만들기만 했거나 bind만 했거나 connect가 실패했어요
    Idle,
    Listening(Arc<Listener>),
    /// connect 중이거나, 이어졌거나, 끊긴 연결
    Conn(Arc<Conn>),
}

struct SockSt {
    role: Role,
    /// 이 소켓이 묶은 포트(닫을 때 돌려줘요). accept로 생긴 소켓은 None이에요.
    port: Option<u32>,
    /// 논블로킹 connect가 실패한 까닭(SO_ERROR가 한 번 꺼내 가요)
    error: Option<SysError>,
    /// 틱(0이면 끝없이)
    rcvtimeo: u64,
    sndtimeo: u64,
    connect_ticks: u64,
}

pub struct Sock {
    st: IrqLock<SockSt>,
}

impl Sock {
    fn with(role: Role) -> Arc<Sock> {
        let st = SockSt { role, port: None, error: None, rcvtimeo: 0, sndtimeo: 0, connect_ticks: CONNECT_TICKS };
        Arc::new(Sock { st: IrqLock::named(&SOCK_CLASS, st) })
    }

    /// 데이터를 주고받을 수 있는(또는 있었던) 연결. 아직이면 ENOTCONN.
    fn conn(&self) -> Result<Arc<Conn>, SysError> {
        self.settle();
        let c = match &self.st.lock().role {
            Role::Conn(c) => c.clone(),
            _ => return Err(SysError::NotConnected),
        };
        match c.connected() {
            Some(Ok(())) => Ok(c),
            _ => Err(SysError::NotConnected),
        }
    }

    /// connect가 실패로 끝났으면 다시 connect할 수 있는 상태로 되돌리고 까닭을 적어 둬요.
    fn settle(&self) {
        let mut s = self.st.lock();
        let failed = match &s.role {
            Role::Conn(c) => c.connected().and_then(|r| r.err()),
            _ => None,
        };
        if failed.is_some() {
            s.error = failed;
            s.role = Role::Idle;
        }
    }
}

/// socket(AF_VSOCK, ...). 장치가 없으면 리눅스에서 vsock 모듈이 없을 때처럼 EAFNOSUPPORT.
pub fn socket(ty: u64, protocol: u64) -> Result<Arc<Sock>, SysError> {
    if !present() {
        return Err(SysError::AfNoSupport);
    }
    if protocol != 0 && protocol != AF_VSOCK as u64 {
        return Err(SysError::ProtoNoSupport);
    }
    // SOCK_DGRAM, SOCK_SEQPACKET은 없어요(virtio-vsock의 기본은 스트림뿐이에요).
    if ty & 0xf != crate::socket::SOCK_STREAM {
        return Err(SysError::SockTypeNoSupport);
    }
    Ok(Sock::with(Role::Idle))
}

/// struct sockaddr_vm(16바이트): u16 종류 | u16 0 | u32 포트 | u32 CID | u8 표시 | 3바이트 0
fn read_addr(ptr: u64, len: u64) -> Result<(u32, u32), SysError> {
    if !(16..=128).contains(&(len as u32 as i32)) {
        return Err(SysError::Invalid);
    }
    let b = syscall::user_bytes(ptr, 16)?;
    if u16::from_le_bytes([b[0], b[1]]) != AF_VSOCK {
        return Err(SysError::AfNoSupport);
    }
    // 표시는 VMADDR_FLAG_TO_HOST(1)만 뜻이 있어요(언제나 호스트로 가니 그대로 받아요).
    if b[2] != 0 || b[3] != 0 || b[12] & !1 != 0 {
        return Err(SysError::Invalid);
    }
    let w = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    Ok((w(8), w(4)))
}

fn write_addr(ptr: u64, lenp: u64, cid: u32, port: u32) -> Result<(), SysError> {
    if ptr == 0 || lenp == 0 {
        return Ok(());
    }
    let b = syscall::user_bytes(lenp, 4)?;
    let room = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if room < 0 {
        return Err(SysError::Invalid);
    }
    let mut a = [0u8; 16];
    a[0..2].copy_from_slice(&AF_VSOCK.to_le_bytes());
    a[4..8].copy_from_slice(&port.to_le_bytes());
    a[8..12].copy_from_slice(&cid.to_le_bytes());
    crate::linux::write_user(ptr, &a[..(room as usize).min(16)])?;
    crate::linux::write_user(lenp, &16u32.to_le_bytes())
}

pub fn bind(v: &Sock, addr: u64, len: u64) -> SysResult {
    let (cid, port) = read_addr(addr, len)?;
    let root = crate::vfs::cred().euid == 0;
    // 커널이 맡아 둔 포트: root도, 이미 묶은 소켓도, 어떤 CID로도 안 돼요.
    if RESERVED.contains(&port) {
        return Err(SysError::Access);
    }
    if port != ANY {
        crate::policy::check_vsock("bind", cid, port)?;
    }
    let mut s = v.st.lock();
    if s.port.is_some() || !matches!(s.role, Role::Idle) {
        return Err(SysError::Invalid);
    }
    if cid != ANY && cid != local_cid() {
        return Err(SysError::AddrNotAvail);
    }
    let mut t = TABLE.lock();
    s.port = Some(if port == ANY {
        t.autobind()?
    } else if port < FIRST_FREE_PORT && !root {
        return Err(SysError::Access);
    } else if t.listeners.contains_key(&port) || !t.bound.insert(port) {
        return Err(SysError::AddrInUse);
    } else {
        port
    });
    Ok(0)
}

pub fn listen(v: &Sock, backlog: u64) -> SysResult {
    let port = v.st.lock().port;
    crate::policy::check_vsock("listen", local_cid(), port.unwrap_or(ANY))?;
    let backlog = (backlog as i32).clamp(1, 128) as usize;
    let mut s = v.st.lock();
    match &s.role {
        Role::Listening(l) => {
            l.q.lock().backlog = backlog;
            return Ok(0);
        }
        Role::Conn(_) => return Err(SysError::Invalid),
        Role::Idle => {}
    }
    // 리눅스 vsock은 묶지 않은 소켓의 listen을 받지 않아요.
    let port = s.port.ok_or(SysError::Invalid)?;
    if RESERVED.contains(&port) {
        return Err(SysError::Access);
    }
    let l = Listener::new(port, false, backlog);
    {
        let mut t = TABLE.lock();
        if t.listeners.contains_key(&port) {
            return Err(SysError::AddrInUse);
        }
        t.listeners.insert(port, l.clone());
    }
    s.role = Role::Listening(l);
    Ok(0)
}

/// 될 때까지 기다려요. nonblock이면 한 번만 보고 EAGAIN, deadline(틱, 0이면 끝없이)이 지나면 EAGAIN.
fn wait_on<T>(id: u64, nonblock: bool, deadline: u64, mut check: impl FnMut() -> Option<Result<T, SysError>>) -> Result<T, SysError> {
    loop {
        let seq = scheduler::poll_seq();
        if let Some(r) = check() {
            return r;
        }
        if nonblock || (deadline != 0 && now() >= deadline) {
            return Err(SysError::Again);
        }
        if scheduler::signal_pending() {
            return Err(SysError::Interrupted);
        }
        if deadline == 0 {
            scheduler::wait_for_pipe(id, seq);
        } else {
            // 시간 제한이 있으면 poll처럼 자요(네트워크 일에는 깨지 않게 mask 0).
            scheduler::wait_for_poll_mask(deadline, seq, 0);
        }
    }
}

fn deadline_of(ticks: u64) -> u64 {
    if ticks == 0 { 0 } else { now().saturating_add(ticks) }
}

/// 돌려주는 값: 새 소켓. 주소는 여기서 적어요(못 적으면 연결도 닫혀요).
pub fn accept(v: &Sock, nonblock: bool, addr: u64, lenp: u64) -> Result<Arc<Sock>, SysError> {
    let (l, timeout) = {
        let s = v.st.lock();
        match &s.role {
            Role::Listening(l) => (l.clone(), s.rcvtimeo),
            _ => return Err(SysError::Invalid),
        }
    };
    let c = wait_on(l.id, nonblock, deadline_of(timeout), || {
        let mut q = l.q.lock();
        match q.conns.pop_front() {
            Some(c) => Some(Ok(c)),
            None if q.closed => Some(Err(SysError::Invalid)),
            None => None,
        }
    })?;
    let (cid, port) = c.peer();
    let new = Sock::with(Role::Conn(c));
    if let Err(e) = write_addr(addr, lenp, cid, port) {
        close(&new);
        return Err(e);
    }
    Ok(new)
}

pub fn connect(v: &Sock, addr: u64, len: u64, nonblock: bool) -> SysResult {
    let (cid, port) = read_addr(addr, len)?;
    crate::policy::check_vsock("connect", cid, port)?;
    v.settle();
    let conn = {
        let mut s = v.st.lock();
        match &s.role {
            Role::Listening(_) => return Err(SysError::Invalid),
            Role::Conn(c) => return Err(if c.connected().is_none() { SysError::Already } else { SysError::IsConn }),
            Role::Idle => {}
        }
        // 루프백은 없어요: 자기 CID, 1번(local), 0번(하이퍼바이저), 다른 VM 모두 갈 길이 없어요.
        if cid != CID_HOST {
            return Err(SysError::NoDevice);
        }
        s.error = None;
        let mut t = TABLE.lock();
        let local = match s.port {
            Some(p) => p,
            None => {
                // 이 소켓이 닫힐 때까지 이 포트를 써요.
                let p = t.autobind()?;
                s.port = Some(p);
                p
            }
        };
        let conn = Conn::new((local, port), false, Phase::Connecting, 0, 0);
        t.insert(&conn)?;
        drop(t);
        s.role = Role::Conn(conn.clone());
        let mut st = conn.st.lock();
        st.deadline = now() + s.connect_ticks.max(1);
        note_deadline(st.deadline);
        st.pend |= P_REQUEST;
        let mut kick = None;
        conn.flush(&mut st, &mut kick);
        drop(st);
        drop(s);
        if let Some(k) = kick {
            k.send();
        }
        conn
    };
    wake_task(); // 마감 시각을 보게 해요.
    if nonblock {
        return Err(SysError::InProgress);
    }
    match wait_on(conn.id, false, 0, || conn.connected()) {
        Ok(()) => Ok(0),
        Err(e) => {
            // 거절·시간 초과, 또는 시그널(리눅스 vsock처럼 접속을 그만둬요). 소켓은 다시 connect할 수 있어요.
            conn.close();
            let mut s = v.st.lock();
            if matches!(&s.role, Role::Conn(c) if c.id == conn.id) {
                s.role = Role::Idle;
            }
            Err(e)
        }
    }
}

/// 읽고 쓸 자리. 사용자 메모리는 잠들었다 깰 때마다 다시 확인해요: 자는 동안 다른 스레드가 munmap했을 수 있어요
/// (확인하지 않고 쓰면 커널이 페이지 폴트로 멈춰요).
pub enum Buf<'a> {
    User(u64, u64),
    Kernel(&'a mut [u8]),
}

fn is_user(p: u64) -> bool {
    (crate::memory::USER_START..crate::memory::USER_END).contains(&p)
}

impl<'a> Buf<'a> {
    /// sys_read처럼 이미 사용자 메모리를 빌려 온 조각이면 주소로 되돌려요.
    pub fn of(b: &'a mut [u8]) -> Buf<'a> {
        let p = b.as_ptr() as u64;
        if is_user(p) { Buf::User(p, b.len() as u64) } else { Buf::Kernel(b) }
    }

    fn len(&self) -> usize {
        match self {
            Buf::User(_, n) => *n as usize,
            Buf::Kernel(b) => b.len(),
        }
    }

    fn rest(&mut self, done: usize) -> Result<&mut [u8], SysError> {
        match self {
            Buf::User(p, n) => {
                let done = done as u64;
                let at = p.checked_add(done).ok_or(SysError::Fault)?;
                syscall::user_bytes_mut(at, (*n - done).min(syscall::MAX_IO))
            }
            Buf::Kernel(b) => Ok(&mut b[done..]),
        }
    }
}

pub fn recv(v: &Sock, mut buf: Buf, flags: u64, nonblock: bool) -> SysResult {
    use crate::socket::{MSG_DONTWAIT, MSG_OOB, MSG_PEEK, MSG_WAITALL};
    if flags & MSG_OOB != 0 {
        return Err(SysError::OpNotSupp);
    }
    let conn = v.conn()?;
    let peek = flags & MSG_PEEK != 0;
    let all = flags & MSG_WAITALL != 0 && !peek;
    let nonblock = nonblock || flags & MSG_DONTWAIT != 0;
    let deadline = deadline_of(v.st.lock().rcvtimeo);
    let total = buf.len();
    let mut done = 0;
    while done < total {
        let r = wait_on(conn.id, nonblock, deadline, || {
            let part = match buf.rest(done) {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            };
            match conn.take(part, peek) {
                Io::Done(n) => Some(Ok(n)),
                Io::Closed => Some(Ok(0)), // 리눅스 vsock도 RST를 파일 끝으로 보여 줘요.
                Io::WouldBlock => None,
            }
        });
        match r {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(_) if done > 0 => break,
            Err(e) => return Err(e),
        }
        if !all {
            break;
        }
    }
    Ok(done as u64)
}

pub fn send(v: &Sock, data: &[u8], flags: u64, nonblock: bool) -> SysResult {
    use crate::socket::{MSG_DONTWAIT, MSG_NOSIGNAL, MSG_OOB};
    if flags & MSG_OOB != 0 {
        return Err(SysError::OpNotSupp);
    }
    let conn = v.conn()?;
    let nonblock = nonblock || flags & MSG_DONTWAIT != 0;
    let deadline = deadline_of(v.st.lock().sndtimeo);
    // 사용자 메모리면 조각을 들고 자지 않고 주소로 기억해요(Buf와 같은 까닭).
    let (at, total) = (data.as_ptr() as u64, data.len());
    let user = is_user(at);
    let mut done = 0;
    while done < total {
        let r = wait_on(conn.id, nonblock, deadline, || {
            let part = if user {
                match syscall::user_bytes(at + done as u64, ((total - done) as u64).min(syscall::MAX_IO)) {
                    Ok(p) => p,
                    Err(e) => return Some(Err(e)),
                }
            } else {
                &data[done..]
            };
            match conn.try_send(part) {
                Io::Done(n) => Some(Ok(n)),
                Io::Closed => Some(Err(SysError::Pipe)),
                Io::WouldBlock => None,
            }
        });
        match r {
            Ok(n) => done += n,
            Err(_) if done > 0 => break,
            Err(e) => {
                if e == SysError::Pipe && flags & MSG_NOSIGNAL == 0 {
                    // signal_self는 기본 동작이 끝내기면 여기서 돌아오지 않아서, 이 함수들이 쥔 연결(Arc)이 영영
                    // 안 풀려요. 이건 표시만 하고 돌아와서, 시스템 호출이 끝나는 자리에서 프로세스가 끝나요.
                    let _ = scheduler::signal_thread(0, scheduler::current_id(), scheduler::SIGPIPE);
                }
                return Err(e);
            }
        }
    }
    Ok(done as u64)
}

/// sendto/sendmsg에 주소가 있으면: 스트림에는 받는 곳을 줄 수 없어요.
pub fn no_dest(v: &Sock) -> SysError {
    if v.conn().is_ok() { SysError::IsConn } else { SysError::OpNotSupp }
}

pub fn shutdown(v: &Sock, how: u64) -> SysResult {
    let conn = v.conn()?;
    conn.shut(how != 1, how != 0);
    Ok(0)
}

/// 마지막 번호가 닫혔어요(socket.rs의 Drop이 불러요). 잠들지 않아요.
pub fn close(v: &Sock) {
    let (role, port) = {
        let mut s = v.st.lock();
        (core::mem::replace(&mut s.role, Role::Idle), s.port.take())
    };
    match role {
        Role::Conn(c) => c.close(),
        Role::Listening(l) => l.close(),
        Role::Idle => {}
    }
    if let Some(p) = port {
        TABLE.lock().bound.remove(&p);
    }
}

pub fn getsockname(v: &Sock, addr: u64, lenp: u64) -> SysResult {
    let (cid, port) = {
        let s = v.st.lock();
        match &s.role {
            Role::Conn(c) => (local_cid(), c.key.0),
            _ => (ANY, s.port.unwrap_or(ANY)),
        }
    };
    write_addr(addr, lenp, cid, port)?;
    Ok(0)
}

pub fn getpeername(v: &Sock, addr: u64, lenp: u64) -> SysResult {
    let (cid, port) = v.conn()?.peer();
    write_addr(addr, lenp, cid, port)?;
    Ok(0)
}

const SOL_SOCKET: u64 = 1;
const SO_TYPE: u64 = 3;
const SO_ERROR: u64 = 4;
const SO_SNDBUF: u64 = 7;
const SO_RCVBUF: u64 = 8;
const SO_RCVTIMEO: u64 = 20;
const SO_SNDTIMEO: u64 = 21;
const SO_ACCEPTCONN: u64 = 30;
const SO_PROTOCOL: u64 = 38;
const SO_DOMAIN: u64 = 39;
// 수준 AF_VSOCK의 옵션(linux/vm_sockets.h)
const SO_VM_BUFFER_SIZE: u64 = 0;
const SO_VM_BUFFER_MAX: u64 = 2;
const SO_VM_CONNECT_TIMEOUT: u64 = 6;
const SO_VM_CONNECT_TIMEOUT_NEW: u64 = 8;

/// struct timeval(초 i64, 마이크로초 i64)을 틱으로. 0이면 "끝없이"예요. 넘치는 값은 아주 긴 시간으로 쳐요.
fn read_timeval(ptr: u64, len: u64) -> Result<u64, SysError> {
    if len < 16 {
        return Err(SysError::Invalid);
    }
    let b = syscall::user_bytes(ptr, 16)?;
    let w = |i: usize| i64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (sec, usec) = (w(0), w(8));
    if !(0..1_000_000).contains(&usec) {
        return Err(SysError::Domain);
    }
    if sec < 0 {
        return Ok(0);
    }
    Ok((sec as u64).saturating_mul(HZ).saturating_add((usec as u64).div_ceil(1_000_000 / HZ)))
}

pub fn setsockopt(v: &Sock, level: u64, name: u64, val: u64, len: u64) -> SysResult {
    match (level, name) {
        // 사용자 메모리는 락을 잡기 전에 읽어요.
        (SOL_SOCKET, SO_RCVTIMEO) => {
            let t = read_timeval(val, len)?;
            v.st.lock().rcvtimeo = t;
        }
        (SOL_SOCKET, SO_SNDTIMEO) => {
            let t = read_timeval(val, len)?;
            v.st.lock().sndtimeo = t;
        }
        (l, SO_VM_CONNECT_TIMEOUT | SO_VM_CONNECT_TIMEOUT_NEW) if l == AF_VSOCK as u64 => {
            let t = read_timeval(val, len)?;
            v.st.lock().connect_ticks = if t == 0 { CONNECT_TICKS } else { t.min(3600 * HZ) };
        }
        // 버퍼 크기는 정해져 있어요(64 KiB). 받아 두기만 해요.
        (l, SO_VM_BUFFER_SIZE..=SO_VM_BUFFER_MAX) if l == AF_VSOCK as u64 => {
            if len < 8 {
                return Err(SysError::Invalid);
            }
            syscall::user_bytes(val, 8)?;
        }
        (SOL_SOCKET, _) => {
            if len < 4 {
                return Err(SysError::Invalid);
            }
            syscall::user_bytes(val, 4)?;
        }
        _ => return Err(SysError::NoProtoOpt),
    }
    Ok(0)
}

fn timeval(ticks: u64) -> Vec<u8> {
    let usec = (ticks % HZ) * (1_000_000 / HZ);
    [(ticks / HZ).to_le_bytes(), usec.to_le_bytes()].concat()
}

pub fn getsockopt(v: &Sock, level: u64, name: u64, val: u64, lenp: u64) -> SysResult {
    let b = syscall::user_bytes(lenp, 4)?;
    let room = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    if room < 0 {
        return Err(SysError::Invalid);
    }
    if (level, name) == (SOL_SOCKET, SO_ERROR) {
        v.settle();
    }
    let out = {
        let mut s = v.st.lock();
        let int = |x: i32| x.to_le_bytes().to_vec();
        match (level, name) {
            (SOL_SOCKET, SO_TYPE) => int(1),
            (SOL_SOCKET, SO_ERROR) => int(s.error.take().map_or(0, |e| e as i32)),
            (SOL_SOCKET, SO_SNDBUF | SO_RCVBUF) => int(BUF_ALLOC as i32),
            (SOL_SOCKET, SO_ACCEPTCONN) => int(matches!(s.role, Role::Listening(_)) as i32),
            (SOL_SOCKET, SO_PROTOCOL) => int(0),
            (SOL_SOCKET, SO_DOMAIN) => int(AF_VSOCK as i32),
            (SOL_SOCKET, SO_RCVTIMEO) => timeval(s.rcvtimeo),
            (SOL_SOCKET, SO_SNDTIMEO) => timeval(s.sndtimeo),
            (l, SO_VM_CONNECT_TIMEOUT | SO_VM_CONNECT_TIMEOUT_NEW) if l == AF_VSOCK as u64 => timeval(s.connect_ticks),
            (l, SO_VM_BUFFER_SIZE..=SO_VM_BUFFER_MAX) if l == AF_VSOCK as u64 => (BUF_ALLOC as u64).to_le_bytes().to_vec(),
            _ => return Err(SysError::NoProtoOpt),
        }
    };
    let n = (room as usize).min(out.len());
    crate::linux::write_user(val, &out[..n])?;
    crate::linux::write_user(lenp, &(n as u32).to_le_bytes())?;
    Ok(0)
}

/// poll/epoll/select: 지금 무엇을 할 수 있나요?
pub fn poll_bits(v: &Sock) -> u16 {
    use crate::socket::{POLLERR, POLLHUP, POLLIN, POLLOUT};
    const POLLRDHUP: u16 = 0x2000;
    v.settle();
    let conn = {
        let s = v.st.lock();
        match &s.role {
            Role::Listening(l) => return if l.q.lock().conns.is_empty() { 0 } else { POLLIN },
            Role::Idle => return POLLOUT | POLLHUP | if s.error.is_some() { POLLERR } else { 0 },
            Role::Conn(c) => c.clone(),
        }
    };
    let mut st = conn.st.lock();
    if st.phase == Phase::Connecting {
        return 0;
    }
    let dead = st.phase == Phase::Dead;
    let eof = st.peer_no_send || st.no_recv || dead;
    let mut bits = 0;
    if !st.rx.is_empty() || eof {
        bits |= POLLIN;
    }
    if eof {
        bits |= POLLRDHUP;
    }
    if dead || (st.no_send && st.peer_no_send) {
        bits |= POLLHUP;
    }
    // 쓰면 바로 EPIPE가 나는 것도 "쓸 수 있음"이에요(기다리지 않으니까요).
    if dead || st.no_send || st.peer_no_recv {
        bits |= POLLOUT;
    } else if st.credit() == 0 {
        st.want_credit = true;
    } else if dev::tx_room(false) || dev::wait_tx(conn.id, false, TxError::Full) {
        bits |= POLLOUT;
    }
    bits
}

/// FIONREAD
pub fn pending(v: &Sock) -> usize {
    v.conn().map_or(0, |c| c.st.lock().rx.len())
}

// ---------------------------------------------------------------------------
// 커널 기록(audit.rs)에 적을 글자
// ---------------------------------------------------------------------------

pub fn addr_text(cid: u32, port: u32) -> String {
    let n = |x: u32| if x == ANY { String::from("any") } else { alloc::format!("{}", x) };
    alloc::format!("vsock:{}:{}", n(cid), n(port))
}

/// struct sockaddr_vm의 바이트들
pub fn audit_addr(b: &[u8]) -> Option<String> {
    let w = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    Some(addr_text(w(8)?, w(4)?))
}

pub fn audit_local_port(v: &Sock) -> Option<u32> {
    v.st.lock().port
}

pub fn audit_peer(v: &Sock) -> Option<String> {
    match &v.st.lock().role {
        Role::Conn(c) => Some(addr_text(CID_HOST, c.key.1)),
        _ => None,
    }
}
