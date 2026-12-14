//! Opt-in JPEG APP1 removal (EXIF and XMP), preserving compressed image scans.
//! Not a universal metadata scrubber: APP13, comments, other formats and
//! steganographic content are outside the contract.
use anyhow::{Result,ensure,bail};

pub(crate) fn strip_jpeg_app1(data:&mut Vec<u8>)->Result<usize>{
    ensure!(data.starts_with(&[0xff,0xd8]),"EXIF removal requires JPEG");
    let mut at=2usize;
    let mut removed=Vec::new();
    let mut seen_scan=false;
    loop{
        let start=at;
        ensure!(data.get(at)==Some(&0xff),"invalid JPEG marker");
        while data.get(at)==Some(&0xff){at+=1}
        let marker=*data.get(at).ok_or_else(||anyhow::anyhow!("truncated JPEG marker"))?;
        at+=1;
        if marker==0xd9{
            ensure!(seen_scan&&at==data.len(),"invalid JPEG end or trailing data");break;
        }
        ensure!(marker!=0xd8&&marker!=0x00&&!(0xd0..=0xd7).contains(&marker),"invalid JPEG marker");
        if marker==0x01{continue}
        let len=data.get(at..at+2).ok_or_else(||anyhow::anyhow!("truncated JPEG segment"))?;
        let size=u16::from_be_bytes([len[0],len[1]]) as usize;
        ensure!(size>=2&&size<=data.len().saturating_sub(at),"invalid JPEG segment length");
        let end=at+size;
        if marker==0xe1{
            // Bound bookkeeping and reject pathological marker counts.
            ensure!(removed.len()<1024,"too many JPEG metadata segments");
            removed.push(start..end);
        }
        at=end;
        if marker==0xda{
            seen_scan=true;
            // Scan entropy-coded bytes. FF00 is escaped data; restart markers
            // stay inside the scan. Any other marker returns to segment parsing.
            loop{
                let Some(next)=data.get(at..).and_then(|b|b.iter().position(|v|*v==0xff))else{bail!("missing JPEG scan end")};
                at+=next;
                let marker_start=at;
                while data.get(at)==Some(&0xff){at+=1}
                let Some(code)=data.get(at).copied()else{bail!("truncated JPEG scan")};
                if code==0x00||(0xd0..=0xd7).contains(&code){at+=1;continue}
                at=marker_start;break
            }
        }
    }
    let count=removed.len();
    // Compact once in-place, without allocating a second full media buffer.
    let mut read=0;let mut write=0;
    for range in removed{
        let size=range.start-read;
        data.copy_within(read..range.start,write);write+=size;read=range.end;
    }
    data.copy_within(read..,write);write+=data.len()-read;data.truncate(write);
    Ok(count)
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn removes_app1_without_touching_scan_or_other_segments(){
        let mut b=vec![0xff,0xd8,0xff,0xe0,0,3,9,0xff,0xe1,0,8,b'E',b'x',b'i',b'f',0,0,
                       0xff,0xda,0,2,1,0xff,0,2,0xff,0xd0,3,0xff,0xd9];
        assert_eq!(strip_jpeg_app1(&mut b).unwrap(),1);
        assert_eq!(b,vec![0xff,0xd8,0xff,0xe0,0,3,9,0xff,0xda,0,2,1,0xff,0,2,0xff,0xd0,3,0xff,0xd9]);
        assert_eq!(strip_jpeg_app1(&mut b).unwrap(),0);
    }
    #[test]fn malformed_or_trailing_data_is_rejected_without_mutating(){
        for mut b in [vec![0xff,0xd8,0xff,0xe1,0,8,1],vec![0xff,0xd8,0xff,0xda,0,2,0xff,0xd9,1],vec![1,2,3]]{
            let original=b.clone();assert!(strip_jpeg_app1(&mut b).is_err());assert_eq!(b,original);
        }
    }
}
