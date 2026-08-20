use crate::config::{Action, Builtin};
use std::process::Command;
use std::thread;

pub fn run(action: &Action) {
    let argv: Vec<String> = match action {
        Action::Builtin(Builtin::None) => return,
        Action::Builtin(Builtin::Lock) => vec!["loginctl".into(), "lock-session".into()],
        Action::Builtin(Builtin::Suspend) => vec!["systemctl".into(), "suspend".into()],
        Action::Builtin(Builtin::Poweroff) => vec!["systemctl".into(), "poweroff".into()],
        Action::Custom(custom) => custom.clone(),
    };
    thread::spawn(
        move || match Command::new(&argv[0]).args(&argv[1..]).status() {
            Ok(status) if status.success() => println!("ran {argv:?}"),
            Ok(status) => eprintln!("{argv:?} exited {status}"),
            Err(error) => eprintln!("{argv:?} failed: {error}"),
        },
    );
}
