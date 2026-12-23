> 50단계를 시작할 때 쓴 설계 메모예요(영어). 만들면서 달라진 것은 [stage-50.md](stage-50.md)가 맞아요.

# Ferrox stage 50: per-command undo — contract between the parallel pieces

Korean comments in the friendly "-해요" style used across the repo,
tag new code with (50단계). Command-line tools print English like `sandbox` does. Do NOT touch: version strings,
README*, docs/ROADMAP.md, docs/NEXT.md, docs/stages/README.md. Never push. Never call mcp__hearthbot__* tools.

## Idea
Kernel keeps, per *command*, the BEFORE state of everything the command touched ("first touch wins"), then undo = swap the
saved state with the current state (so redo = the same swap again). State-based, not an operation log:
  - names:  (dir inode, name) -> child inode before (or none)
  - content: old blocks/size of a file, only the parts overwritten/cut
  - attributes: mode/uid/gid/atime/mtime
Deleted inodes stay alive because the journal "opens" them (existing opens count: unlinked-but-open files are kept until closed).
On disk, held inodes have nlink 0, so after a crash the next mount already frees them as orphans (no leak, no corruption).
History lives in kernel memory: it is gone after a reboot (documented limit).

## Who is recorded
cred.undo: Option<Arc<Handle>> inherited by fork/exec, cannot be removed.
 - recorder modes (each child / each typed line is its own command): `on` (login shells, unsealed), `each` (sealed)
 - `run`: the whole process tree from here is one command (sealed)
 - tty rule: once the recorder has read from a terminal, one typed line = one command (epoch advances on tty read).
   Otherwise a new command starts at the first fork after the recorder reaped a child (so a pipeline is one command).
 - sealed: nobody inside can forget history, change limits, reboot, or unmount/format a disk that holds history.
 - strict: when the budget is full, changes that destroy old data fail with ENOSPC instead of dropping old history.

## Kernel text interface
`/proc/self/undo` — one write = one request (only to your own /proc/self/undo; trailing newline ok; words split by spaces):
  on [strict] | each [strict] | run [strict]      start recording (EBUSY if already inside a sealed session; EINVAL bad word)
  next                                            recorder only: start a new command now
  undo last|ID [skip]      redo last|ID [skip]    skip = leave out the conflicting items and undo the rest
  to ID                                           undo ID and everything after it (newest first), stops at first problem
  check ID|last            dry run of undo        show ID|last       what the command changed
  kill ID                  SIGKILL every process still running in that command, wait for them
  forget ID|all            limit ram=MiB disk=PERCENT      (root, not sandboxed, not sealed)
write() returns the length, or -1 with errno: ENOENT no such command / nothing to undo, EBUSY still running,
EPERM not allowed, EEXIST later changes conflict, ERANGE history was not kept (too big / dropped), EINVAL bad request, ENOSPC.
After ANY request (success or failure) reading /proc/self/undo (same process) returns the reply, tab-separated lines:
  ok\t<verb>\t<ID>[\tID...]              or   error\t<code>\t<message>      code: none|running|denied|conflict|lost|bad|space|io
  then zero or more detail lines (max 1000, then `more\t<N>`):
  undo/redo/to :  restored\tPATH  removed\tPATH  replaced\tPATH  content\tPATH  mode\tPATH
                  outside\tTEXT        (cannot be undone: e.g. `connect tcp 10.0.2.2:80`)
                  skipped\tPATH\tWHO\tWHAT
  show         :  info\t<ID>\t<state>\t<label>\t<uid>\t<pid>\t<unix time>  then
                  deleted\tPATH  created\tPATH  replaced\tPATH  content\tPATH  mode\tPATH  outside\tTEXT
  conflict     :  conflict\tPATH\t<command N|outside>\t<name|content|mode|gone|inside|moved>
  check        :  ok\tcheck\tID or error\tconflict..., then the undo lines it would do
Directories that disappear/reappear are listed like files (path has no trailing slash).
With no pending reply the file reads as status:  mode\tnone|on|each|run  sealed\t0|1  strict\t0|1  session\tN  command\tID (one per line).
Opening for O_RDWR, write then read (offset 0, use pread or lseek) works too.

`/proc/undo` — history, one JSON object per line, oldest first, only what the reader may see (root unsandboxed: all; else own):
 {"cmd":12,"session":3,"pid":57,"uid":0,"t":1797925735.949550,"what":"rm -rf project","state":"done","names":4,"files":0,
  "held":123456,"later":[14],"later_outside":false,"outside":["connect tcp 10.0.2.2:80"],"lost":""}
 state: running | done | undone | lost.  Commands that changed nothing are not listed.
`/proc/undo_status` — key\tvalue lines: commands, running, undone, dropped, undo, redo, refused, held_ram, limit_ram, held_disk, limit_disk (bytes).
Audit (/proc/audit): every line written by a recorded process gets "cmd":ID; new events
  {"ev":"undo","op":"undo|redo|kill|forget|drop|start|refused","cmds":[12],"restored":N,...,"outside":[...],"ret":0}.

## `undo` user program (c/programs/undo.c, static musl, small; same style as sandbox.c)
 undo                     undo the last command (repeat = go further back)
 undo ID                  undo that command        undo -k [ID]  kill what still runs in it first
 undo -p [ID]             preview (check), change nothing
 undo -s [ID]             skip conflicting items
 undo to ID               undo ID and everything after it
 undo redo [ID]           undo the undo
 undo list [-j]           history (table; -j raw JSON lines)     undo show [ID]
 undo run [-s] [-v] -- cmd...    run cmd as one recorded command (-s strict, -v print "undo: command N" to stderr)
 undo each [-s] -- cmd...        every child of cmd is its own command (agent harness)
 undo on [cmd...]                start a recorded shell (or cmd) (unsealed)
 undo forget ID|all    undo limit ...    undo status    undo demo
Exit codes: 0 ok, 1 nothing to undo/refused/conflict, 2 usage. Clear English messages, e.g.
 `undid command 12: rm -rf project` + summary `  4 names restored` + `  not undoable: connect tcp 10.0.2.2:80`.

## FS primitives (kernel/src/fs/undo.rs as `impl FileSystem`, kernel/src/diskfs/undo.rs as `impl DiskFs`; `mod undo;` in fs.rs / diskfs.rs)
Both file systems get the same method names. ino is usize (ram) / u32 (disk). No journal logic here, only mechanics.
  undo_detach(dir, name) -> Result<ino, SysError>
      take the name away. Works for files and for directories (even non-empty). nlink: file -1; dir -2 (saturating) and parent dir -1.
      Updates dir mtime/ctime. Frees the inode only if nlink==0 && opens==0 (caller holds it with opened()).
  undo_attach(dir, name, ino) -> Result<(), SysError>
      put an existing inode at a free name (Exists if taken). nlink: file +1; dir +2 and parent +1. Never frees.
      Disk: on failure (NoSpace) nothing may be half done.
  undo_begin(ino) -> Result<Saved, SysError>           remember the current size (cheap; for ram files that still point into the initrd keep the &'static slice, zero copy)
  undo_save(ino, &mut Saved, off: u64, len: u64) -> Result<u64, SysError>      BEFORE a write to [off, off+len): keep every old block that will be overwritten
      and is not kept yet (only below the size at undo_begin). returns bytes newly held.
  undo_save_cut(ino, &mut Saved, new_len: u64) -> Result<u64, SysError>        BEFORE set_size(new_len) that shrinks: keep what is cut off.
      Cutting to 0 must not copy: move the whole Vec (ram) / the whole block map (disk) into Saved, leaving the file empty (size 0).
  undo_swap(ino, &mut Saved) -> Result<(), SysError>   exchange: the file gets its saved content and size back, Saved now describes what the file had just before
      (so calling it twice is a no-op). Must handle: file grew, shrank, was cut and rewritten, holes. On error leave both sides as they were.
      Does not touch mode/uid/gid; mtime/ctime = now is fine (caller restores times).
  undo_release(Saved)                                   free what Saved holds
  undo_held(&Saved) -> u64                              bytes held
Ram Saved: whole content (FileData, moved or static) or 4 KiB blocks (BTreeMap<u32, Vec<u8>/Box>) + size; keep `total`/`static_bytes` right
  (they count only what is in the tree; what Saved holds is counted by the caller). MAP_SHARED pages (shm.rs) are the real content while mapped:
  add to shm.rs `sync_back(ino)` (copy cached frames into the file data) and `refresh(ino)` (after a swap: frames past the end dropped, others reloaded);
  the caller calls them around these functions (the FS lock must not be held while taking the shm lock the wrong way: rank DISK 28 < SHM 61 is the allowed order).
Disk Saved: { size, shadow: u32 } where shadow (0 = none yet) is a hidden inode (S_IFREG, nlink 0, opened once) whose block map holds the old blocks at the
  same file index. undo_save = copy-on-write: allocate a new block for the file (copy the old bytes when the write is partial), point the file at it, and give
  the OLD block to the shadow. Order matters for crashes: first the file's pointer changes, then the shadow gets the old block (a leaked block is fine, a doubly
  owned block is not). A hole that gets written needs an explicit zero block in the shadow. undo_release destroys the shadow inode (its blocks are freed).
  Interaction: closed()/orphan cleanup at mount must keep working (a crash leaves orphans which mount frees).
Privacy: put `mod undo;` in fs.rs/diskfs.rs so the child module can use private fields. `FileData` etc. can be used directly.
