use crate::compat::String;

// An `ls`-style string from a mode with its file type bits.
pub(crate) fn format_unix_mode(mode: u32) -> String {
    let mut s = String::with_capacity(10);

    // File type
    s.push(match (mode >> 12) & 0xF {
        0o01 => 'p', // FIFO
        0o02 => 'c', // Character device
        0o04 => 'd', // Directory
        0o06 => 'b', // Block device
        0o12 => 'l', // Symbolic link
        0o14 => 's', // Socket
        _ => '-',
    });

    // Owner permissions
    s.push(if mode & 0o400 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o200 != 0 { 'w' } else { '-' });
    s.push(if mode & 0o4000 != 0 {
        if mode & 0o100 != 0 { 's' } else { 'S' }
    } else if mode & 0o100 != 0 {
        'x'
    } else {
        '-'
    });

    // Group permissions
    s.push(if mode & 0o040 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o020 != 0 { 'w' } else { '-' });
    s.push(if mode & 0o2000 != 0 {
        if mode & 0o010 != 0 { 's' } else { 'S' }
    } else if mode & 0o010 != 0 {
        'x'
    } else {
        '-'
    });

    // Other permissions
    s.push(if mode & 0o004 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o002 != 0 { 'w' } else { '-' });
    s.push(if mode & 0o1000 != 0 {
        if mode & 0o001 != 0 { 't' } else { 'T' }
    } else if mode & 0o001 != 0 {
        'x'
    } else {
        '-'
    });

    s
}
