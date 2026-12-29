//! Convite por link. O link leva o código da sala, a senha e o nome do host; como o código é
//! sorteado a cada sala, ele deixa de valer quando ela fecha.
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use std::path::PathBuf;

/// Página que abre o app (pasta docs/ publicada no GitHub Pages).
pub const PAGE: &str = "https://iamwhgamer.github.io/blocktuber/";
const SCHEME: &str = "blocktuber://sala/";

#[derive(Debug, PartialEq, Clone)]
pub struct Invite {
    pub code: String,
    pub password: String,
    pub host: String,
}

impl Invite {
    pub fn link(&self) -> String {
        format!("{PAGE}#{}.{}.{}", self.code, B64.encode(&self.password), B64.encode(&self.host))
    }

    /// Aceita o link da página, o blocktuber:// ou só o final dele.
    pub fn parse(text: &str) -> Option<Invite> {
        let text = text.trim();
        if text.len() > 600 {
            return None;
        }
        let tail = text.strip_prefix(SCHEME).or_else(|| text.strip_prefix(PAGE).and_then(|t| t.strip_prefix('#'))).unwrap_or(text);
        let mut parts = tail.trim_end_matches('/').split('.');
        let code = parts.next()?.to_uppercase();
        let word = |p: &str, max: usize| String::from_utf8(B64.decode(p).ok()?).ok().filter(|s| s.chars().count() <= max && !s.chars().any(char::is_control));
        let password = word(parts.next()?, 40)?;
        let host = word(parts.next()?, 24)?;
        (parts.next().is_none() && code.len() == 8 && code.bytes().all(|b| b.is_ascii_alphanumeric()) && !password.is_empty()).then_some(Invite { code, password, host })
    }
}

/// Onde a segunda cópia do app deixa o link para a que já está aberta.
fn inbox() -> PathBuf {
    crate::config::home().join("convite.txt")
}

/// O link que veio na linha de comando.
pub fn from_args() -> Option<String> {
    std::env::args().skip(1).find(|a| a.starts_with("blocktuber:"))
}

pub fn leave_for_running_app(link: &str) {
    let _ = std::fs::create_dir_all(crate::config::home()).and_then(|_| std::fs::write(inbox(), link));
}

pub fn take_pending() -> Option<Invite> {
    let text = std::fs::read_to_string(inbox()).ok()?;
    let _ = std::fs::remove_file(inbox());
    Invite::parse(&text)
}

/// Ensina o Windows a abrir links blocktuber:// com este programa (só no seu usuário).
pub fn register_scheme() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let Ok(exe) = std::env::current_exe() else { return };
        let open = format!("\"{}\" \"%1\"", exe.display());
        const KEY: &str = "HKCU\\Software\\Classes\\blocktuber";
        let command = format!("{KEY}\\shell\\open\\command");
        std::thread::spawn(move || {
            for args in [[KEY, "/ve", "/d", "URL:BlockTuber"], [KEY, "/v", "URL Protocol", "/d"], [command.as_str(), "/ve", "/d", open.as_str()]] {
                let mut reg = std::process::Command::new("reg");
                reg.arg("add").args(args);
                if args[3] == "/d" {
                    reg.arg("");
                }
                let _ = reg.arg("/f").creation_flags(0x0800_0000).output(); // sem janela preta
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_vai_e_volta() {
        let i = Invite { code: "K7MPX2QA".into(), password: "senha com espaço.e#ponto".into(), host: "João".into() };
        let link = i.link();
        assert_eq!(Invite::parse(&link), Some(i.clone()));
        let tail = link.split('#').nth(1).unwrap();
        assert_eq!(Invite::parse(&format!("blocktuber://sala/{tail}/")), Some(i));
    }

    #[test]
    fn recusa_lixo() {
        for bad in ["", "blocktuber://sala/", "K7MPX2QA", "K7MPX2QA..", "curto.YQ.YQ", "K7MPX2QA.YQ.YQ.a", "K7MPX2QA.!!.YQ"] {
            assert_eq!(Invite::parse(bad), None, "{bad}");
        }
    }
}
