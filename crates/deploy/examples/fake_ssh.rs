//! Stands in for `ssh` in the smoke test: it connects to nothing and runs the SFTP server of
//! this machine (`FAKE_SSH_SERVER`) on its own stdin and stdout, in the folder `FAKE_SSH_HOME`.
//! With the host `refused` it fails as ssh does.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "refused") {
        eprintln!("ssh: connect to host refused port 22: Connection refused");
        std::process::exit(255);
    }
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let status = std::process::Command::new(var("FAKE_SSH_SERVER")).current_dir(var("FAKE_SSH_HOME")).status().expect("the SFTP server");
    std::process::exit(status.code().unwrap_or(1));
}
