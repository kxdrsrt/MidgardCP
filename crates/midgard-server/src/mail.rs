//! Outgoing mail: SMTP (lettre) or, without `mail.smtp_url`, the log (development). Sending never blocks a request.
//! Every mail has a complete plain-text part and an HTML part (branded, see `mail.brand` in the config).

use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use midgard_core::config::{MailBrand, MailConfig};

#[derive(Clone)]
pub enum Mailer {
    Smtp {
        transport: Box<AsyncSmtpTransport<Tokio1Executor>>,
        from: Mailbox,
        brand: Box<MailBrand>,
    },
    Log,
    /// Tests: mails are kept in memory (recipient, subject, plain-text body).
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<Vec<(String, String, String)>>>),
}

/// `smtps://`, or `smtp://` with `tls=required` (lettre's `smtp://` alone is plain text).
fn encrypted(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "smtps"
            || (u.scheme() == "smtp" && u.query_pairs().any(|(k, v)| k == "tls" && v == "required"))
    })
}

impl Mailer {
    /// `public_url` is where the icons shipped with MidgardCP (`/mail/<name>.png`) are reachable from the mail client.
    pub fn from_config(cfg: &MailConfig, public_url: &str) -> anyhow::Result<Self> {
        let Some(url) = cfg.smtp_url.as_deref() else {
            return Ok(Self::Log);
        };
        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::from_url(url)?;
        if let Some(var) = &cfg.smtp_password_env {
            let pw = std::env::var(var).map_err(|_| anyhow::anyhow!("{var} is not set"))?;
            // Empty means "no authentication" (compose files always pass the variable).
            if !pw.is_empty() {
                anyhow::ensure!(
                    encrypted(url),
                    "mail.smtp_url would send the password unencrypted: use smtp://…:587?tls=required (STARTTLS) \
                     or smtps://…:465"
                );
                let user = url::Url::parse(url)
                    .ok()
                    .map(|u| u.username().to_string())
                    .unwrap_or_default();
                builder = builder.credentials(Credentials::new(user, pw));
            }
        }
        let mut brand = cfg.brand.clone();
        let base = public_url.trim_end_matches('/');
        for l in &mut brand.links {
            if let Some(i) = l.icon.as_mut()
                && !i.starts_with("http")
            {
                *i = format!("{base}/mail/{i}.png");
            }
        }
        Ok(Self::Smtp {
            transport: Box::new(builder.build()),
            from: cfg.from.parse()?,
            brand: Box::new(brand),
        })
    }

    /// Sends in the background (plain text plus HTML); failures are logged, never shown to the requester (no account
    /// probing).
    pub fn send(&self, to: &str, mail: Mail) {
        match self {
            Self::Log => tracing::info!(
                to,
                subject = mail.subject,
                "mail (no SMTP configured):\n{}",
                mail.body
            ),
            #[cfg(test)]
            Self::Memory(m) => m
                .lock()
                .expect("lock")
                .push((to.into(), mail.subject, mail.body)),
            Self::Smtp {
                transport,
                from,
                brand,
            } => {
                let msg = match to
                    .parse::<Mailbox>()
                    .map_err(anyhow::Error::from)
                    .and_then(|to| {
                        Message::builder()
                            .from(from.clone())
                            .to(to)
                            .subject(mail.subject.as_str())
                            .multipart(MultiPart::alternative_plain_html(
                                mail.text(brand),
                                mail.html(brand),
                            ))
                            .map_err(anyhow::Error::from)
                    }) {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!("mail to {to} not built: {e}");
                        return;
                    }
                };
                let transport = transport.clone();
                let to = to.to_string();
                tokio::spawn(async move {
                    if let Err(e) = transport.send(msg).await {
                        tracing::warn!("mail to {to} failed: {e}");
                    }
                });
            }
        }
    }
}

/// What a mail says. The plain-text part and the HTML part are both made from this, so they cannot drift apart.
struct Parts<'a> {
    /// `Hello ` and the account name: the name is bold in the HTML part.
    hello: &'a str,
    name: &'a str,
    /// Paragraphs before the button; the text part puts the bare link after the last one (`text:` + newline + link).
    intro: Vec<&'a str>,
    /// Button label and the link behind it.
    button: Option<(&'a str, &'a str)>,
    /// Label (`Or enter this code:`) and the code, shown big in the HTML part.
    code: Option<(&'a str, &'a str)>,
    /// Small print below.
    outro: Vec<&'a str>,
}

pub struct Mail {
    pub subject: String,
    /// Plain text, complete (link and code included).
    pub body: String,
    hello: String,
    name: String,
    sections: Vec<Section>,
}

enum Section {
    Text(String),
    Button(String, String),
    Code(String, String),
    Small(String),
}

impl Mail {
    fn new(subject: impl Into<String>, p: &Parts) -> Self {
        let mut body = format!("{}{},\n\n", p.hello, p.name);
        let mut sections = Vec::new();
        let last = p.intro.len().saturating_sub(1);
        for (i, t) in p.intro.iter().enumerate() {
            sections.push(Section::Text((*t).into()));
            match p.button {
                Some((_, url)) if i == last => body.push_str(&format!("{t}:\n{url}\n\n")),
                _ => body.push_str(&format!("{t}\n\n")),
            }
        }
        if let Some((label, url)) = p.button {
            sections.push(Section::Button(label.into(), url.into()));
        }
        if let Some((label, code)) = p.code {
            sections.push(Section::Code(label.into(), code.into()));
            body.push_str(&format!("{label} {code}\n\n"));
        }
        for t in &p.outro {
            sections.push(Section::Small((*t).into()));
        }
        body.push_str(&p.outro.join("\n"));
        body.push('\n');
        Self {
            subject: subject.into(),
            body,
            hello: p.hello.into(),
            name: p.name.into(),
            sections,
        }
    }

    /// Table layout with inline CSS (mail clients ignore style sheets), one column of at most 560 px, readable on a
    /// phone. Light body on a dark header: it keeps its look when a client darkens mails.
    pub fn html(&self, brand: &MailBrand) -> String {
        const FONT: &str = "Avenir Next,Helvetica Neue,Arial,sans-serif";
        let name = esc(&brand.name);
        let header = match brand.logo_url.as_deref() {
            Some(url) => format!(
                r#"<img src="{}" width="{w}" alt="{name}" style="display:block;margin:0 auto;border:0;width:{w}px;max-width:100%;height:auto">"#,
                esc(url),
                w = brand.logo_width
            ),
            None => format!(
                r#"<span style="font:700 24px {FONT};color:#FFF3E6;letter-spacing:.04em">{name}</span>"#
            ),
        };
        let p = |size: &str, color: &str, text: &str| {
            format!(
                r#"<p style="margin:0 0 16px;font:400 {size} {FONT};color:{color}">{}</p>"#,
                esc(text)
            )
        };
        let mut inner = format!(
            r#"<p style="margin:0 0 16px;font:400 16px/1.5 {FONT};color:#2A1209">{}<strong>{}</strong>,</p>"#,
            esc(&self.hello),
            esc(&self.name)
        );
        for section in &self.sections {
            match section {
                Section::Text(t) => inner.push_str(&p("16px/1.5", "#2A1209", t)),
                Section::Small(t) => inner.push_str(&p("13px/1.5", "#6B4A36", t)),
                Section::Button(label, url) => inner.push_str(&format!(
                    r#"<table role="presentation" align="center" cellpadding="0" cellspacing="0" border="0" style="margin:8px auto 24px"><tr><td align="center" bgcolor="{bg}" style="border-radius:8px"><a href="{url}" style="display:inline-block;padding:14px 32px;font:700 16px {FONT};color:{fg};text-decoration:none;border-radius:8px">{label}</a></td></tr></table>"#,
                    bg = esc(&brand.accent_color),
                    fg = esc(&brand.accent_text_color),
                    url = esc(url),
                    label = esc(label),
                )),
                Section::Code(label, code) => inner.push_str(&format!(
                    r#"<p style="margin:0 0 8px;font:400 14px/1.4 {FONT};color:#6B4A36;text-align:center">{label}</p><table role="presentation" align="center" cellpadding="0" cellspacing="0" border="0" style="margin:0 auto 24px"><tr><td align="center" bgcolor="{bg}" style="background:{bg};border:2px solid {edge};border-radius:10px;padding:14px 26px"><span style="font:900 36px/1.1 Menlo,Consolas,'Courier New',monospace;letter-spacing:.16em;color:#FFC247;-webkit-text-stroke:1px #FFC247;-webkit-user-select:all;user-select:all">{code}</span></td></tr></table>"#,
                    label = esc(label),
                    // groups stay together on one line
                    code = esc(code).replace(' ', "&nbsp;"),
                    bg = esc(&brand.header_color),
                    edge = esc(&brand.accent_color),
                )),
            }
        }
        let cells = brand
            .links
            .iter()
            .map(|l| {
                let icon = l.icon.as_deref().map_or(String::new(), |i| {
                    format!(
                        r#"<img src="{}" width="16" height="16" alt="" style="vertical-align:middle;border:0;margin-right:6px">"#,
                        esc(i)
                    )
                });
                format!(
                    r#"<td style="padding:0 12px;white-space:nowrap"><a href="{}" style="color:#FFC247;text-decoration:none;font:600 13px {FONT}">{icon}<span style="vertical-align:middle">{}</span></a></td>"#,
                    esc(&l.url),
                    esc(&l.label)
                )
            })
            .collect::<String>();
        let footer_links = if cells.is_empty() {
            String::new()
        } else {
            format!(
                r#"<table role="presentation" align="center" cellpadding="0" cellspacing="0" border="0" style="margin:0 auto 16px"><tr>{cells}</tr></table>"#
            )
        };
        let header_bg = esc(&brand.header_color);
        format!(
            r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light"><title>{title}</title></head>
<body style="margin:0;padding:0;background:#EFE4D8">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" bgcolor="#EFE4D8"><tr><td align="center" style="padding:24px 12px">
<table role="presentation" width="560" cellpadding="0" cellspacing="0" border="0" style="width:560px;max-width:100%">
<tr><td align="center" bgcolor="{header_bg}" style="background:{header_bg};padding:28px 24px;border-radius:12px 12px 0 0">{header}</td></tr>
<tr><td bgcolor="#FFF3E6" style="background:#FFF3E6;padding:32px 32px 16px">{inner}</td></tr>
<tr><td align="center" bgcolor="{header_bg}" style="background:{header_bg};padding:24px 24px 20px;border-radius:0 0 12px 12px;font:400 11px/1.6 {FONT};color:#A8927F">{footer_links}<div style="height:1px;line-height:1px;font-size:1px;background:#3A2218;margin:0 0 14px">&nbsp;</div><p style="margin:0 0 6px">{legal}</p><p style="margin:0">Powered by <a href="https://github.com/kxdrsrt/MidgardCP" style="color:#C9B4A3;text-decoration:underline">MidgardCP</a> &nbsp;·&nbsp; Made by <a href="{MADE_BY_URL}" style="color:{accent};font-weight:700;text-decoration:none">Chuu</a></p></td></tr>
</table>
</td></tr></table>
</body></html>"##,
            title = esc(&self.subject),
            accent = esc(&brand.accent_color),
            legal = esc(&legal_line(&brand.name)),
        )
    }

    /// The plain-text part with the footer (links, legal notice, credit).
    pub fn text(&self, brand: &MailBrand) -> String {
        let mut t = self.body.clone();
        t.push_str("\n--\n");
        for l in &brand.links {
            t.push_str(&format!("{}: {}\n", l.label, l.url));
        }
        t.push_str(&format!(
            "\n{}\nPowered by MidgardCP · Made by Chuu ({MADE_BY_URL})\n",
            legal_line(&brand.name)
        ));
        t
    }
}

/// Credit line in every mail, link and page footer (not configurable).
const MADE_BY_URL: &str = "https://github.com/kxdrsrt";

fn legal_line(name: &str) -> String {
    format!(
        "Ragnarok Online is a trademark of Gravity Co., Ltd. {name} is a fan-run private server and is not affiliated with or endorsed by Gravity."
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn de(locale: &str) -> bool {
    locale.starts_with("de")
}

pub fn verify_mail(locale: &str, name: &str, link: &str) -> Mail {
    if de(locale) {
        Mail::new(
            "E-Mail-Adresse bestätigen",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec!["bitte bestätige deine E-Mail-Adresse"],
                button: Some(("E-Mail bestätigen", link)),
                code: None,
                outro: vec![
                    "Der Link gilt 48 Stunden. Wenn du dich nicht registriert hast, ignoriere diese Mail.",
                ],
            },
        )
    } else {
        Mail::new(
            "Confirm your e-mail address",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec!["Please confirm your e-mail address"],
                button: Some(("Confirm e-mail", link)),
                code: None,
                outro: vec![
                    "The link is valid for 48 hours. If you did not sign up, ignore this mail.",
                ],
            },
        )
    }
}

/// Sign-in by e-mail: a button for one click, and the code for typing in (when the mail is read on another device).
/// The subject does not show the code (it would be readable on a lock screen).
pub fn login_link_mail(locale: &str, name: &str, link: &str, code: &str, minutes: i32) -> Mail {
    if de(locale) {
        let small = format!(
            "Link und Code gelten {minutes} Minuten und nur einmal. Hast du das nicht angefordert, ignoriere diese Mail – ohne sie kommt niemand in dein Konto."
        );
        Mail::new(
            "Anmelden",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec!["mit einem Klick anmelden"],
                button: Some(("Anmelden", link)),
                code: Some(("Oder gib diesen Code ein:", code)),
                outro: vec![&small],
            },
        )
    } else {
        let small = format!(
            "Link and code are valid for {minutes} minutes and work once. If you did not ask for this, ignore this mail – nobody gets in without it."
        );
        Mail::new(
            "Sign in",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec!["Sign in with one click"],
                button: Some(("Sign in", link)),
                code: Some(("Or enter this code:", code)),
                outro: vec![&small],
            },
        )
    }
}

/// Confirms a sensitive step for an account without a password (code only; no link).
pub fn confirm_code_mail(locale: &str, name: &str, code: &str, minutes: i32) -> Mail {
    if de(locale) {
        let small = format!(
            "Er gilt {minutes} Minuten und nur einmal. Warst du das nicht, ändere sofort die Sicherheit deines E-Mail-Postfachs."
        );
        Mail::new(
            "Bestätigungscode",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec!["hier ist dein Code, um den Schritt in deinem Konto zu bestätigen"],
                button: None,
                code: Some(("Dein Code:", code)),
                outro: vec![&small],
            },
        )
    } else {
        let small = format!(
            "It is valid for {minutes} minutes and works once. If this was not you, secure your mailbox right away."
        );
        Mail::new(
            "Confirmation code",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec!["Here is your code to confirm the step in your account"],
                button: None,
                code: Some(("Your code:", code)),
                outro: vec![&small],
            },
        )
    }
}

/// Sign-up without a password: the account is made when the link is opened or the code entered.
pub fn signup_link_mail(locale: &str, name: &str, link: &str, code: &str, minutes: i32) -> Mail {
    if de(locale) {
        let small = format!(
            "Link und Code gelten {minutes} Minuten. Wolltest du dich nicht registrieren, ignoriere diese Mail; dann wird nichts angelegt."
        );
        Mail::new(
            "Konto anlegen",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec!["mit einem Klick dein Konto anlegen und anmelden"],
                button: Some(("Konto anlegen", link)),
                code: Some(("Oder gib diesen Code ein:", code)),
                outro: vec![&small],
            },
        )
    } else {
        let small = format!(
            "Link and code are valid for {minutes} minutes. If you did not want to sign up, ignore this mail; nothing is created."
        );
        Mail::new(
            "Create your account",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec!["Create your account and sign in with one click"],
                button: Some(("Create account", link)),
                code: Some(("Or enter this code:", code)),
                outro: vec![&small],
            },
        )
    }
}

/// Sent when somebody registers with an address that already has an account (the API answers the same either way).
pub fn already_registered_mail(locale: &str, name: &str, link: &str) -> Mail {
    if de(locale) {
        Mail::new(
            "Es gibt bereits ein Konto mit dieser Adresse",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec![
                    "jemand wollte mit dieser E-Mail-Adresse ein neues Konto anlegen. Es gibt aber schon eines.",
                    "Passwort vergessen? Hier kannst du ein neues setzen",
                ],
                button: Some(("Neues Passwort setzen", link)),
                code: None,
                outro: vec!["Wenn du das nicht warst, ignoriere diese Mail."],
            },
        )
    } else {
        Mail::new(
            "An account with this address already exists",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec![
                    "Somebody tried to register a new account with this e-mail address, but one already exists.",
                    "Forgot your password? Set a new one here",
                ],
                button: Some(("Set a new password", link)),
                code: None,
                outro: vec!["If this was not you, ignore this mail."],
            },
        )
    }
}

pub fn reset_mail(locale: &str, name: &str, link: &str) -> Mail {
    if de(locale) {
        Mail::new(
            "Passwort zurücksetzen",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec!["über diesen Link setzt du ein neues Passwort"],
                button: Some(("Passwort zurücksetzen", link)),
                code: None,
                outro: vec![
                    "Der Link gilt 1 Stunde. Danach sind alle Sitzungen abgemeldet. Wenn du das nicht angefordert hast, ignoriere diese Mail.",
                ],
            },
        )
    } else {
        Mail::new(
            "Reset your password",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec!["Set a new password with this link"],
                button: Some(("Reset password", link)),
                code: None,
                outro: vec![
                    "The link is valid for 1 hour. All sessions are signed out afterwards. If you did not ask for this, ignore this mail.",
                ],
            },
        )
    }
}

/// Staff answered a support ticket.
pub fn ticket_answered_mail(locale: &str, name: &str, subject: &str, link: &str) -> Mail {
    if de(locale) {
        let intro = format!("das Team hat auf dein Ticket „{subject}“ geantwortet");
        Mail::new(
            format!("Antwort auf dein Ticket: {subject}"),
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec![&intro],
                button: Some(("Ticket öffnen", link)),
                code: None,
                outro: vec!["Antworte bitte dort, nicht auf diese Mail."],
            },
        )
    } else {
        let intro = format!("The team replied to your ticket \"{subject}\"");
        Mail::new(
            format!("Reply to your ticket: {subject}"),
            &Parts {
                hello: "Hello ",
                name,
                intro: vec![&intro],
                button: Some(("Open ticket", link)),
                code: None,
                outro: vec!["Please answer there, not to this mail."],
            },
        )
    }
}

/// Sent to the old address after an account was deleted (by its owner or by staff on request).
pub fn account_deleted_mail(locale: &str, name: &str) -> Mail {
    if de(locale) {
        Mail::new(
            "Dein Konto wurde gelöscht",
            &Parts {
                hello: "Hallo ",
                name,
                intro: vec![
                    "dein Web-Konto wurde gelöscht: Anmeldung, E-Mail-Adresse, Verknüpfungen, Tickets und wartende Inbox-Einträge sind entfernt. Buchungen, Sicherheitsprotokoll und Vote-Verlauf bleiben ohne Bezug zu dir erhalten.",
                    "Deine Spielkonten im Spiel selbst sind davon nicht betroffen.",
                ],
                button: None,
                code: None,
                outro: vec!["War das nicht deine Absicht, melde dich beim Team."],
            },
        )
    } else {
        Mail::new(
            "Your account was deleted",
            &Parts {
                hello: "Hello ",
                name,
                intro: vec![
                    "Your web account was deleted: sign-in, e-mail address, links, tickets and waiting inbox entries are gone. Bookings, the security log and the vote history stay without a link to you.",
                    "Your game accounts in the game itself are not affected.",
                ],
                button: None,
                code: None,
                outro: vec!["If you did not mean to do this, contact the team."],
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_only_over_tls() {
        assert!(encrypted("smtps://resend@smtp.resend.com:465"));
        assert!(encrypted("smtp://resend@smtp.resend.com:587?tls=required"));
        assert!(!encrypted("smtp://resend@smtp.resend.com:587"));
        assert!(!encrypted("smtp://x@y:587?tls=opportunistic"));
    }

    fn brand() -> MailBrand {
        MailBrand {
            name: "BurningRO".into(),
            logo_url: Some("https://cp.test/media/site/logo-1.png".into()),
            accent_color: "#FF7A00".into(),
            links: vec![midgard_core::config::MailLink {
                label: "Forum".into(),
                url: "https://board.test".into(),
                icon: Some("https://cp.test/mail/forum.png".into()),
            }],
            ..MailBrand::default()
        }
    }

    #[test]
    fn sign_in_mail_has_a_button_a_code_and_a_complete_text_part() {
        let m = login_link_mail("en", "Ann", "https://cp.test/magic#tok", "123 456", 15);
        assert_eq!(m.subject, "Sign in", "the code is not in the subject");
        // text part: link and code stay
        assert!(
            m.body
                .contains("Sign in with one click:\nhttps://cp.test/magic#tok")
        );
        assert!(m.body.contains("Or enter this code: 123 456"));
        let html = m.html(&brand());
        assert!(html.contains(r#"href="https://cp.test/magic#tok""#));
        assert!(html.contains(">Sign in</a>"), "button, not a bare URL");
        assert!(html.contains("bgcolor=\"#FF7A00\""));
        assert!(
            html.contains("123&nbsp;456"),
            "code in a box, groups kept together"
        );
        assert!(html.contains("<strong>Ann</strong>"), "the name is bold");
        assert!(html.contains(r#"src="https://cp.test/media/site/logo-1.png""#));
        assert!(html.contains(r#"href="https://board.test""#));
        assert!(
            !html.contains(">https://cp.test/magic#tok<"),
            "URL is not shown as text"
        );
    }

    #[test]
    fn german_mails_follow_the_account_language() {
        let m = login_link_mail("de-AT", "Ann", "https://cp.test/magic#t", "111 222", 15);
        assert_eq!(m.subject, "Anmelden");
        assert!(m.html(&brand()).contains(">Anmelden</a>"));
        assert!(
            reset_mail("de", "Ann", "https://cp.test/r")
                .html(&brand())
                .contains("Passwort zurücksetzen")
        );
        assert!(
            verify_mail("en", "Ann", "https://cp.test/v")
                .html(&brand())
                .contains("Confirm e-mail")
        );
    }

    #[test]
    fn user_supplied_text_is_escaped_in_html() {
        let m = ticket_answered_mail(
            "en",
            "<b>Ann</b>",
            "\"><script>x</script>",
            "https://cp.test/t?a=1&b=2",
        );
        let html = m.html(&MailBrand::default());
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<b>Ann"));
        assert!(html.contains("a=1&amp;b=2"));
        // the text part is raw text
        assert!(m.body.contains("a=1&b=2"));
    }

    #[test]
    fn footer_has_links_with_icons_the_legal_notice_and_the_credit() {
        let mut b = brand();
        b.links.push(midgard_core::config::MailLink {
            label: "Discord".into(),
            url: "https://discord.gg/x".into(),
            icon: Some("https://cp.test/mail/discord.png".into()),
        });
        let m = verify_mail("en", "Ann", "https://cp.test/v");
        let html = m.html(&b);
        assert!(html.contains(r#"src="https://cp.test/mail/discord.png""#));
        assert!(html.contains(r#"href="https://discord.gg/x""#));
        assert!(html.contains("trademark of Gravity Co., Ltd."));
        assert!(
            html.contains(r#"href="https://github.com/kxdrsrt""#)
                && html
                    .contains(r##"color:#FF7A00;font-weight:700;text-decoration:none">Chuu</a>"##)
        );
        let text = m.text(&b);
        assert!(text.contains("Discord: https://discord.gg/x"));
        assert!(text.contains("Made by Chuu"));
        assert!(
            text.starts_with(&m.body),
            "the text part keeps the complete mail body"
        );
    }

    #[test]
    fn without_a_logo_the_header_shows_the_name() {
        let html = verify_mail("en", "Ann", "https://cp.test/v").html(&MailBrand::default());
        assert!(html.contains("MidgardCP"));
        assert!(!html.contains("<img"));
    }
}
