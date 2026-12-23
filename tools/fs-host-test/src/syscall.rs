#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysError {
    NotFound = 2, Io = 5, NoMemory = 12, Busy = 16, Exists = 17, NotDir = 20, IsDir = 21, Invalid = 22,
    NoSpace = 28, NotEmpty = 39, Perm = 1, NameTooLong = 36, FileTooBig = 27, ReadOnly = 30,
}
