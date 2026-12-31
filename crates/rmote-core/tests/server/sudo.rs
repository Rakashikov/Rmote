//! Plays `sudo`: asks on the side of errors, and reads the password from what comes in.

use std::sync::{Arc, atomic::Ordering};

use russh::{Channel, ChannelMsg, server::Msg};

use super::{Shared, Sudo, sftp};

/// Says something on the side of errors.
async fn complain(channel: &Channel<Msg>, text: &str) {
    let _ = channel
        .extended_data_bytes(1, text.as_bytes().to_vec())
        .await;
}

async fn end(channel: &Channel<Msg>, code: u32) {
    let _ = channel.exit_status(code).await;
    let _ = channel.close().await;
}

pub(super) async fn run(
    mut channel: Channel<Msg>,
    command: Vec<u8>,
    sudo: Option<Sudo>,
    tree: Option<sftp::Tree>,
    shared: Arc<Shared>,
    scripts: Vec<(&'static str, &'static str)>,
) {
    let Some(sudo) = sudo else {
        complain(&channel, "env: 'sudo': No such file or directory\n").await;
        return end(&channel, 127).await;
    };
    if let Some(says) = sudo.says {
        complain(&channel, says).await;
        return end(&channel, 1).await;
    }
    if let Some(password) = sudo.password {
        let mut heard = Vec::new();
        for _ in 0..3 {
            complain(&channel, "rmote-asks").await;
            while !heard.contains(&b'\n') {
                match channel.wait().await {
                    Some(ChannelMsg::Data { data }) => heard.extend_from_slice(&data),
                    Some(ChannelMsg::Close) | None => return,
                    Some(_) => {}
                }
            }
            shared.sudo_tries.fetch_add(1, Ordering::SeqCst);
            let is_right = heard == [password.as_bytes(), b"\n"].concat();
            heard.clear();
            if is_right {
                break;
            }
            complain(&channel, "Sorry, try again.\n").await;
        }
    }
    let words = sftp::words(&command);
    let is_su = words[0] == b"su";
    if sudo.only_su && !is_su {
        let why = "Sorry, user me is not allowed to execute '/bin/sh' as root on here.\n";
        complain(&channel, why).await;
        return end(&channel, 1).await;
    }
    assert_eq!(words[1], b"-c");
    let script = &words[2];
    if script.windows(11).any(|it| it == b"sftp-server") {
        if sudo.no_files {
            complain(&channel, "rmote-none\n").await;
            return end(&channel, 3).await;
        }
        complain(&channel, "rmote-ready\n").await;
        let desk = sftp::Desk::new(tree.unwrap()).run_by_root();
        russh_sftp::server::run(channel.into_stream(), desk).await;
        return;
    }
    let script = script.strip_prefix(b"echo rmote-ready >&2; ").unwrap();
    let text = String::from_utf8_lossy(script).into_owned();
    let known = scripts.iter().find(|(words, _)| text.contains(words));
    if let Some((_, said)) = known {
        shared.root_scripts.lock().unwrap().push(text);
        complain(&channel, "rmote-ready\n").await;
        let _ = channel.data_bytes(said.as_bytes().to_vec()).await;
        return end(&channel, 0).await;
    }
    let (code, said) = tree.unwrap().run(script).unwrap();
    // Both in one piece, as a fast program does it.
    complain(
        &channel,
        &format!("rmote-ready\n{}", String::from_utf8_lossy(&said)),
    )
    .await;
    end(&channel, code).await;
}
