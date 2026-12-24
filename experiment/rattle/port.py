"""Extract a pinned AnTT source tree and adapt only platform calls for a Windows x64 performance experiment."""
import argparse
from pathlib import Path, PurePosixPath
import subprocess
import hashlib
import json
import shutil

REV = "3237c1496bb7566637d2bacf51c67d8c984d4e56"
URL = "https://github.com/anthropics/rattle.git"
HERE = Path(__file__).resolve().parent


def extract(repo, dst):
    if subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"]).decode().strip() != REV:
        raise ValueError("wrong revision")
    dst.mkdir(parents=True)
    names = ["antt/Cargo.toml", "antt/Cargo.lock", "antt/LICENSE", "antt/NOTICE.md",
             "antt/README.md", "antt/crates", "antt/kernels", "antt/lib", "antt/tools/agda2antt",
             "antt/fixtures", "rattle/reference", "rattle/bootstrap", "rattle/logic", "rattle/README.md",
             "LICENSE", "NOTICE"]
    files=subprocess.check_output(["git","-C",repo,"ls-tree","-r","-z",REV,"--",*names])
    with subprocess.Popen(["git","-C",repo,"cat-file","--batch"],stdin=subprocess.PIPE,stdout=subprocess.PIPE) as p:
        for row in files.split(b'\0'):
            if not row:continue
            line,name=row.split(b'\t',1)
            mode,kind,oid=line.split()
            if kind!=b'blob' or mode not in (b'100644',b'100755'):continue
            member=name.decode()
            path = PurePosixPath(member)
            if path.is_absolute() or ".." in path.parts or ":" in member or "\\" in member:
                raise ValueError(member)
            if path.name == "con.rs":
                path = path.with_name("construct.rs")
            if any(Path(p).is_reserved() for p in path.parts):
                raise ValueError(member)
            target = dst / path
            target.parent.mkdir(parents=True, exist_ok=True)
            p.stdin.write(oid+b"\n")
            p.stdin.flush()
            a,b,c=p.stdout.readline().split()
            if a!=oid or b!=b"blob":raise ValueError(member)
            payload=p.stdout.read(int(c))
            if len(payload)!=int(c) or p.stdout.read(1)!=b"\n":raise ValueError(member)
            target.write_bytes(payload)
        p.stdin.close()
        if p.wait():raise ValueError("cat-file")


def links(repo, dst):
    files=subprocess.check_output(["git","-C",repo,"ls-tree","-r","-z",REV,"--","antt/crates","antt/kernels",
        "antt/tools/agda2antt","antt/lib","antt/fixtures/accept","antt/fixtures/reject","rattle/reference","rattle/logic","rattle/bootstrap"])
    with subprocess.Popen(["git","-C",repo,"cat-file","--batch","--follow-symlinks"],stdin=subprocess.PIPE,stdout=subprocess.PIPE) as p:
        for row in files.split(b'\0'):
            if not row.startswith(b"120000 "):continue
            name=row.split(b'\t',1)[1]
            path=PurePosixPath(name.decode())
            if path.is_absolute() or ".." in path.parts or ":" in str(path) or "\\" in str(path) or any(Path(k).is_reserved() for k in path.parts):
                raise ValueError(name)
            p.stdin.write(REV.encode()+b":"+name+b'\n')
            p.stdin.flush()
            head=p.stdout.readline().split()
            if len(head)!=3:raise ValueError((name,head))
            a,b,c=head
            payload=p.stdout.read(int(c))
            if len(payload)!=int(c) or p.stdout.read(1)!=b'\n':raise ValueError(name)
            if b==b'blob':
                target=dst/path
                target.parent.mkdir(parents=True,exist_ok=True)
                target.write_bytes(payload)
        p.stdin.close()
        if p.wait():raise ValueError("cat-file")


def patch(root):
    stamps = {}
    def updated(path, transform):
        file = root/path
        original = file.read_bytes()
        current = transform(original.decode()).encode()
        if current == original:
            raise ValueError("patch failed " + path)
        file.write_bytes(current)
        stamps[path]=dict(before=hashlib.sha256(original).hexdigest(), after=hashlib.sha256(current).hexdigest())
    def replace(path, old, new):
        updated(path, lambda s:s.replace(old,new))
    def between(source, first, final, replacement):
        return source[:source.index(first)] + replacement + source[source.index(final,source.index(first)):]
    replace("crates/antt-refiner/src/lib.rs", "mod con;", '#[path = "construct.rs"]\nmod con;')
    replace("crates/antt-meter/src/lib.rs","std::os::unix::fs::FileExt::read_at","std::os::windows::fs::FileExt::seek_read")
    def process(s):
        return s[:s.index("pub fn exit_now")] + """
pub fn exit_now(code: u8) -> ! { std::process::exit(i32::from(code)) }
pub fn exit_where_memory_ran_out(_: u8, _: &'static str) {}
pub fn no_huge_pages() {}
pub fn is_a_background_job() -> bool { false }
pub fn pid_alive(pid: u32) -> bool { pid > 0 }
"""
    updated("crates/antt-process-sys/src/lib.rs",process)
    def lower(s):
        return between(s, '        use std::os::unix::fs::MetadataExt', '\n    }\n',
                       '        // Fail closed for mutable imported folder caches in this benchmark.\n        let _ = unheld;\n        self.all.is_empty()')
    updated("crates/antt-elab/src/session/below.rs",lower)
    replace("crates/antt-elab/src/interface.rs", "use std::os::unix::fs::FileExt as _;", """
trait PositionedRead {
    fn read_exact_at(&self, bytes: &mut [u8], at: u64) -> std::io::Result<()>;
}
impl PositionedRead for std::fs::File {
    fn read_exact_at(&self, mut bytes: &mut [u8], mut at: u64) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !bytes.is_empty() {
            let n = self.seek_read(bytes, at)?;
            if n == 0 { return Err(std::io::ErrorKind::UnexpectedEof.into()); }
            at += n as u64;
            bytes = &mut bytes[n..];
        }
        Ok(())
    }
}
""")
    shim = (HERE/"win_mapping.rs").read_text(encoding="utf8")
    for f in ("crates/antt-values/src/raw.rs","kernels/judge/src/raw.rs",
              "crates/antt-appendvec/src/reserve.rs"):
        updated(f, lambda s:s.replace("libc::","windows_mapping::")+"\n"+shim)
    def identity(s):
        return between(s, '    let mut exe = std::fs::File::open("/proc/self/exe")', '\n}\n', """
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut h = antt_text::hash::Sha256::new();
    h.bytes(&bytes);
    Ok(h.finish().to_hex())
""")
    updated("crates/antt-elab/src/artifact.rs", identity)
    def proved(s):
        return between(s, '#[cfg(not(miri))]\nunsafe extern "C"', '/// Fresh memory', """
unsafe fn mmap(at: usize, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> usize {
    // SAFETY: arguments passed through to the shim, no address hints accepted.
    let ptr = unsafe {windows_mapping::mmap(at as *mut _, len, prot, flags, fd, offset)};
    if ptr.is_null() { usize::MAX } else {ptr as usize}
}
unsafe fn munmap(at: usize, len: usize) -> i32 {
    // SAFETY: the shim only grants single, fixed-size reservations.
    unsafe {windows_mapping::munmap(at as *mut _,len)}
}
unsafe fn madvise(_: usize, _: usize, _: i32) -> i32 {-1}
""") + "\n" + shim
    updated("kernels/proved/store/src/raw.rs", proved)
    (root.parent/"patches.json").write_text(json.dumps(stamps, indent=2),encoding="utf8")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo",type=Path)
    parser.add_argument("dst",type=Path)
    parser.add_argument("--reuse-extraction",action="store_true")
    args=parser.parse_args()
    if not args.reuse_extraction:
        extract(args.repo,args.dst)
        links(args.repo,args.dst)
        shutil.copytree(args.dst/"antt/lib",args.dst/"rattle/antt/lib")
    patch(args.dst/"antt")
