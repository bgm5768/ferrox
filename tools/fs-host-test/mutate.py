import shutil, subprocess, os, sys
import os; SRC=os.path.dirname(os.path.abspath(__file__)); D='/tmp/mut'
M=[('diskfs/undo.rs','if !self.undo_moves_any(f, depth, base, moved)? {','if true {','disk'),('diskfs/undo.rs','if !self.undo_moves_any(f, depth, base, moved)? {','if false {','bigdir'),('diskfs/undo.rs','self.write_inode(ino, &inode)?;\n        let mut entry','let mut entry','disk'),
 # (파일, 원래, 바꿈, 잡아야 할 시험)
('diskfs/undo.rs','(size - (i * BLOCK_SIZE) as u64).min(BLOCK_SIZE as u64) as usize','BLOCK_SIZE.min(((size - (i * BLOCK_SIZE) as u64) as usize).max(BLOCK_SIZE))','disk'),
('diskfs/undo.rs','if now_size > size && size % BLOCK_SIZE as u64 != 0 {','if false {','disk'),
('diskfs/undo.rs','data[within..].fill(0);\n                    self.put_block(b, &data)?;','','disk'),
('diskfs/undo.rs','self.free_from(&mut shadow, end)?;','','disk'),
('diskfs/undo.rs','if map != shadow.without_map().map() {','if false {','crash'),
('diskfs/undo.rs','None => saved.kept.insert(i, i + 1),','None => {}','disk'),
('diskfs/undo.rs','if self.undo_need(dir, slot * DIRENT_SIZE / BLOCK_SIZE)? > self.free_blocks {','if false {','bigdir'),
('diskfs/undo.rs','let _ = self.undo_free(&new[linked..]);','','disk'),
('diskfs/undo.rs','return Ok(if giving { (k, 0) } else { (0, k) });','return Ok((k, 0));','disk'),
('diskfs/undo.rs','self.undo_free(&trash)?;','','disk'),
('diskfs/undo.rs','self.cache.remove(&b);','','disk'),
('fs/undo.rs','let (first, end) = (size / BLOCK, now_len.div_ceil(BLOCK));','let (first, end) = (size.div_ceil(BLOCK), now_len.div_ceil(BLOCK));','ram'),
('fs/undo.rs','self.static_bytes += size;','','ram'),
('fs/undo.rs','overlay(&mut v, blocks);\n                v\n','v\n','ram'),
('shm.rs','truncate(ino, data.len());','','shm'),
]
bad=0
for f,a,b,t in M:
    shutil.rmtree(D+'/src',ignore_errors=True); os.makedirs(D,exist_ok=True)
    shutil.copytree(SRC+'/src',D+'/src'); shutil.copy(SRC+'/Cargo.toml',D)
    p=f'{D}/src/{f}'; s=open(p).read(); assert s.count(a)>=1,(f,a)
    open(p,'w').write(s.replace(a,b,1))
    r=subprocess.run(['cargo','build','--release','-q'],cwd=D,capture_output=True,text=True)
    if r.returncode: print('NO BUILD',a[:50],r.stderr[-400:]); bad+=1; continue
    args={'disk':['disk','1','80','4000'],'ram':['ram','1','60','4000'],'crash':['crash','1','6000'],'shm':['shm','1','40','4000'],'bigdir':['bigdir']}[t]
    try: r=subprocess.run([D+'/target/release/fs-host-test']+args,capture_output=True,text=True,timeout=60); rc=r.returncode
    except subprocess.TimeoutExpired: rc='timeout'
    print('caught' if rc not in (0,) else 'MISSED', '|', a[:70].replace('\n',' '))
    bad+=rc==0
print('missed',bad)
