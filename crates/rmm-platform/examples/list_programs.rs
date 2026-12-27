//! Print the installed programs of this machine as JSON, read exactly as the
//! agent reads them. The PSA's rule tests use it through
//! `.github/actions/list-programs`.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let list = rmm_platform::software::collect().ok_or("only Windows has a program list")?;
    let programs = list.value.ok_or(list.error.unwrap_or_default())?;
    println!("{}", serde_json::to_string(&programs)?);
    Ok(())
}
