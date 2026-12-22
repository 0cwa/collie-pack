//! Commands for what the window does with buttons: Molly, pausing CollieSocket,
//! the local KDE push server, the tunnel's SSH key, the subscriber login and logs.
//! Each sends the same request, or calls the same function, as the window.

use crate::{ensure_supervisor, read_hidden_line, reply_detail, route_request, status};
use pack_core::{
    client,
    paths::Dirs,
    proto::{MollyParameters, ProviderCredentials, Request, Status},
    recovery::Zeroizing,
    remote::EndpointPolicy,
    supervisor,
};
use std::{
    io::{Read, Write},
    time::Duration,
};

/// The window's words for the Molly setting.
pub fn molly_line(status: &Status) -> String {
    let Some(origin) = &status.molly_origin else {
        return "Molly notifications off".into();
    };
    if status.molly_incomplete {
        "Some Molly registrations are outside the saved settings. Check the server, then turn off and resume Molly notifications without importing again.".into()
    } else if !status.relay_enabled {
        "Molly settings saved. Resume CollieSocket to receive notifications.".into()
    } else if !status.colliesocket.responding {
        "Molly settings saved. Waiting for CollieSocket.".into()
    } else {
        format!("Molly notifications on · {origin}")
    }
}

/// The server the window would fill in when the user does not type one.
fn molly_origin(status: &Status, asked: Option<String>) -> Result<String, String> {
    let fixed = match &status.remote {
        Some(remote) if remote.endpoint_policy == EndpointPolicy::SelfHostedOnly => {
            Some(remote.public_url.clone())
        }
        _ => status.molly_origin.clone(),
    };
    asked
        .or(fixed)
        .or_else(|| {
            status
                .devices
                .iter()
                .find(|d| d.mode == "molly_primary")
                .and_then(|d| d.endpoint_origin.clone())
        })
        .or_else(|| status.remote.as_ref().map(|r| r.public_url.clone()))
        .ok_or_else(|| "Give the push server with --origin https://<your-push-server>.".into())
}

const MOLLY_USAGE: &str = "usage: collie-pack-headless molly [status]\n\
       collie-pack-headless molly connect [--origin https://<host>] [--replace] [--stdin]\n\
       collie-pack-headless molly on [--origin https://<host>]\n\
       collie-pack-headless molly off";

pub fn molly(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let action = args.first().map_or("status", String::as_str);
    let mut origin = None;
    let mut replace = false;
    let mut from_stdin = false;
    let mut rest = args.iter().skip(1);
    while let Some(option) = rest.next() {
        match (action, option.as_str()) {
            ("connect" | "on", "--origin") if origin.is_none() => {
                origin = Some(rest.next().ok_or(MOLLY_USAGE)?.clone());
            }
            ("connect", "--replace") => replace = true,
            ("connect", "--stdin") => from_stdin = true,
            // Never echo the argument: it may be Molly's line, which holds a password.
            _ => return Err(MOLLY_USAGE.into()),
        }
    }
    match action {
        "status" => {
            let status = status(dirs)?;
            println!("{}", molly_line(&status));
            if status.molly_origin.is_none() {
                println!(
                    "To set up, scan the code from `collie-pack-headless link-qr` in Molly’s UnifiedPush settings, then run `collie-pack-headless molly connect`."
                );
            }
            Ok(())
        }
        "off" => {
            set_molly(dirs, None, None, false)?;
            println!("Molly notifications off. Linked Collie devices still receive encrypted notifications.");
            Ok(())
        }
        "on" => {
            let origin = molly_origin(&status(dirs)?, origin)?;
            molly_notice(&origin);
            set_molly(dirs, Some(origin), None, false)
        }
        "connect" => {
            let line = if from_stdin {
                molly_input(&mut std::io::stdin().lock())?
            } else {
                read_hidden_line("Molly’s “connection add” line (hidden): ")?.ok_or(
                    "Pipe Molly’s “connection add” line in with --stdin, or run this in a terminal.",
                )?
            };
            let line = line.trim();
            let status = status(dirs)?;
            let account = line.split(' ').nth(2);
            let registered = status
                .devices
                .iter()
                .any(|d| d.mode == "molly_primary" && d.account_id.as_deref() == account);
            if registered && !replace {
                return Err("This account already has a Molly registration. Add --replace to replace it; linked Collie devices on this account will stop receiving notifications until you pair them again.".into());
            }
            let origin = molly_origin(&status, origin)?;
            molly_notice(&origin);
            if replace {
                eprintln!("Linked Collie devices on this account will stop receiving notifications. Pair them again afterwards.");
            }
            set_molly(dirs, Some(origin), Some(line.to_owned()), replace)
        }
        _ => Err(MOLLY_USAGE.into()),
    }
}

/// Molly's line from a pipe, bounded as CollieSocket bounds it.
fn molly_input(reader: &mut impl Read) -> Result<Zeroizing<String>, String> {
    const MAX_BYTES: u64 = 4096;
    let mut line = Zeroizing::new(String::new());
    reader
        .take(MAX_BYTES + 1)
        .read_to_string(&mut line)
        .map_err(|_| "cannot read Molly’s line from stdin")?;
    if line.len() as u64 > MAX_BYTES {
        return Err("Molly parameters are too long.".into());
    }
    Ok(line)
}

/// What the window asks the user to confirm before enabling.
fn molly_notice(origin: &str) {
    eprintln!("Molly receives unencrypted notifications without message text through {origin}. Only current accounts and this server are allowed. Collie notifications stay encrypted.");
}

fn set_molly(
    dirs: &Dirs,
    origin: Option<String>,
    line: Option<String>,
    replace: bool,
) -> Result<(), String> {
    ensure_supervisor(dirs)?;
    let enabling = origin.is_some();
    let reply = client::request(
        dirs,
        &Request::SetMolly {
            origin,
            parameters: line.map(MollyParameters),
            replace,
        },
        Duration::from_secs(60),
    )?;
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "Molly settings could not be saved.".into()));
    }
    if let Some(warning) = reply.cleanup_warning {
        eprintln!("warning: {warning}");
    }
    let accepted = reply.detail.and_then(|d| d["provider_accepted"].as_bool());
    if accepted == Some(false) {
        eprintln!("Registered, but the server did not accept the test notification. Check your push server.");
    }
    if enabling {
        println!("Molly settings saved.");
    }
    Ok(())
}

pub fn relay(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let enabled = match args {
        [action] if action == "pause" => false,
        [action] if action == "resume" => true,
        _ => return Err("usage: collie-pack-headless relay pause|resume".into()),
    };
    ensure_supervisor(dirs)?;
    let status = route_request(dirs, Request::SetRelay { enabled })?;
    println!(
        "{}",
        match (enabled, status.enrolled) {
            (false, _) => "CollieSocket paused. Push servers and other services stay running.",
            (true, true) => "CollieSocket resumed.",
            (true, false) => "CollieSocket is ready to start once a device is paired.",
        }
    );
    Ok(())
}

pub fn local_server(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let enabled = match args {
        [action] if action == "on" => true,
        [action] if action == "off" => false,
        _ => return Err("usage: collie-pack-headless local-server on|off".into()),
    };
    ensure_supervisor(dirs)?;
    let status = route_request(dirs, Request::SetLocalProvider { enabled })?;
    if enabled {
        println!(
            "Local KDE push server turned on at {}. Only programs on this computer, or inside this container, can reach it.",
            status.whistle_url
        );
    } else {
        println!("Local KDE push server turned off.");
    }
    Ok(())
}

/// Pack's public SSH key for tuns.sh, made on first request. The hint goes to
/// standard error so that standard output is the key alone.
pub fn ssh_key(dirs: &Dirs) -> Result<(), String> {
    println!("{}", dirs.remote().ensure_ssh_key()?);
    eprintln!("For tuns.sh: run `ssh pico.sh`, open Manage keys, press c and add this public key.");
    Ok(())
}

/// What the phone's ntfy app needs for the public push server.
pub fn login(dirs: &Dirs) -> Result<(), String> {
    ensure_supervisor(dirs)?;
    let login: ProviderCredentials = reply_detail(client::request(
        dirs,
        &Request::ProviderCredentials,
        Duration::from_secs(10),
    )?)?;
    eprintln!("Private: anyone with this password can read your push server. Keep it out of chats and logs.");
    println!(
        "Server: {}\nUsername: {}\nPassword: {}",
        login.public_url, login.user, login.password
    );
    Ok(())
}

const LOG_NAMES: &str =
    "supervisor, colliesocket, whistle_local, whistle_public, connector or backup";

pub fn logs(dirs: &Dirs, args: &[String]) -> Result<(), String> {
    let usage =
        || format!("usage: collie-pack-headless logs <name> [--lines <count>]\nnames: {LOG_NAMES}");
    let (service, lines) = match args {
        [service] => (service, None),
        [service, flag, count] if flag == "--lines" => {
            (service, Some(count.parse().map_err(|_| usage())?))
        }
        _ => return Err(usage()),
    };
    let tail = supervisor::read_service_logs(dirs, service, lines)
        .map_err(|e| format!("{e}\n{}", usage()))?;
    if tail.lines.is_empty() {
        eprintln!("Nothing in {} yet.", tail.file_name);
    }
    let mut out = std::io::stdout().lock();
    for line in &tail.lines {
        // A log can quote a remote server: keep its control codes off the terminal.
        let shown: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        if writeln!(out, "{shown}").is_err() {
            return Ok(());
        }
    }
    if tail.truncated {
        eprintln!("Only the end of {} is shown.", tail.file_name);
    }
    Ok(())
}
