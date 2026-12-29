use mt1887_cdd::{decompress_firmware, recompress_firmware, verify};
use std::{env, fs, io::Write};

fn save(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(bytes)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice(){
        [cmd,input] if cmd=="verify"=>{
            verify(&fs::read(input)?)?;
            println!("A814 round trip is byte-identical across the entire flash.");
        }
        [cmd,input,out] if cmd=="decompress"=>save(out,&decompress_firmware(&fs::read(input)?)?)?,
        [cmd,template,raw,out] if cmd=="recompress"=>save(out,&recompress_firmware(&fs::read(template)?,&fs::read(raw)?)?)?,
        _=>return Err("Usage: mt1887-cdd verify FLASH | decompress FLASH RAW | recompress TEMPLATE RAW OUTPUT".into())
    }
    Ok(())
}
