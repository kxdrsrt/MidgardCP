//! Outgoing mail: SMTP (lettre) or, without `mail.smtp_url`, the log (development). Sending never blocks a request.

use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use midgard_core::config::MailConfig;

#[derive(Clone)]
pub enum Mailer {
    Smtp {
        transport: Box<AsyncSmtpTransport<Tokio1Executor>>,
        from: Mailbox,
    },
    Log,
    /// Tests: mails are kept in memory.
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
    pub fn from_config(cfg: &MailConfig) -> anyhow::Result<Self> {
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
        Ok(Self::Smtp {
            transport: Box::new(builder.build()),
            from: cfg.from.parse()?,
        })
    }

    /// Sends in the background; failures are logged, never shown to the requester (no account probing).
    pub fn send(&self, to: &str, subject: &str, body: String) {
        match self {
            Self::Log => tracing::info!(to, subject, "mail (no SMTP configured):\n{body}"),
            #[cfg(test)]
            Self::Memory(m) => m
                .lock()
                .expect("lock")
                .push((to.into(), subject.into(), body)),
            Self::Smtp { transport, from } => {
                let msg = match to
                    .parse::<Mailbox>()
                    .map_err(anyhow::Error::from)
                    .and_then(|to| {
                        Message::builder()
                            .from(from.clone())
                            .to(to)
                            .subject(subject)
                            .header(ContentType::TEXT_PLAIN)
                            .body(body)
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

pub struct Mail {
    pub subject: String,
    pub body: String,
}

/// Plain-text mails in German or English (account locale).
pub fn verify_mail(locale: &str, name: &str, link: &str) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: "E-Mail-Adresse bestätigen".into(),
            body: format!(
                "Hallo {name},\n\nbitte bestätige deine E-Mail-Adresse:\n{link}\n\nDer Link gilt 48 Stunden. Wenn du dich nicht registriert hast, ignoriere diese Mail.\n"
            ),
        }
    } else {
        Mail {
            subject: "Confirm your e-mail address".into(),
            body: format!(
                "Hello {name},\n\nplease confirm your e-mail address:\n{link}\n\nThe link is valid for 48 hours. If you did not sign up, ignore this mail.\n"
            ),
        }
    }
}

/// Sign-in by e-mail: a link for one click, and the code for typing in (when the mail is read on another device).
pub fn login_link_mail(locale: &str, name: &str, link: &str, code: &str, minutes: i32) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: format!("Anmelden: {code}"),
            body: format!(
                "Hallo {name},\n\nmit einem Klick anmelden:\n{link}\n\nOder gib diesen Code ein: {code}\n\nLink und Code gelten {minutes} Minuten und nur einmal. Hast du das nicht angefordert, ignoriere diese Mail – ohne sie kommt niemand in dein Konto.\n"
            ),
        }
    } else {
        Mail {
            subject: format!("Sign in: {code}"),
            body: format!(
                "Hello {name},\n\nsign in with one click:\n{link}\n\nOr enter this code: {code}\n\nLink and code are valid for {minutes} minutes and work once. If you did not ask for this, ignore this mail – nobody gets in without it.\n"
            ),
        }
    }
}

/// Confirms a sensitive step for an account without a password (code only; no link).
pub fn confirm_code_mail(locale: &str, name: &str, code: &str, minutes: i32) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: format!("Bestätigungscode: {code}"),
            body: format!(
                "Hallo {name},\n\ndein Code, um den Schritt in deinem Konto zu bestätigen: {code}\n\nEr gilt {minutes} Minuten und nur einmal. Warst du das nicht, ändere sofort die Sicherheit deines E-Mail-Postfachs.\n"
            ),
        }
    } else {
        Mail {
            subject: format!("Confirmation code: {code}"),
            body: format!(
                "Hello {name},\n\nyour code to confirm the step in your account: {code}\n\nIt is valid for {minutes} minutes and works once. If this was not you, secure your mailbox right away.\n"
            ),
        }
    }
}

/// Sign-up without a password: the account is made when the link is opened or the code entered.
pub fn signup_link_mail(locale: &str, name: &str, link: &str, code: &str, minutes: i32) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: format!("Konto anlegen: {code}"),
            body: format!(
                "Hallo {name},\n\nmit einem Klick dein Konto anlegen und anmelden:\n{link}\n\nOder gib diesen Code ein: {code}\n\nLink und Code gelten {minutes} Minuten. Wolltest du dich nicht registrieren, ignoriere diese Mail; dann wird nichts angelegt.\n"
            ),
        }
    } else {
        Mail {
            subject: format!("Create your account: {code}"),
            body: format!(
                "Hello {name},\n\ncreate your account and sign in with one click:\n{link}\n\nOr enter this code: {code}\n\nLink and code are valid for {minutes} minutes. If you did not want to sign up, ignore this mail; nothing is created.\n"
            ),
        }
    }
}

/// Sent when somebody registers with an address that already has an account (the API answers the same either way).
pub fn already_registered_mail(locale: &str, name: &str, link: &str) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: "Es gibt bereits ein Konto mit dieser Adresse".into(),
            body: format!(
                "Hallo {name},\n\njemand wollte mit dieser E-Mail-Adresse ein neues Konto anlegen. Es gibt aber schon eines.\nPasswort vergessen? Hier kannst du ein neues setzen:\n{link}\n\nWenn du das nicht warst, ignoriere diese Mail.\n"
            ),
        }
    } else {
        Mail {
            subject: "An account with this address already exists".into(),
            body: format!(
                "Hello {name},\n\nsomebody tried to register a new account with this e-mail address, but one already exists.\nForgot your password? Set a new one here:\n{link}\n\nIf this was not you, ignore this mail.\n"
            ),
        }
    }
}

pub fn reset_mail(locale: &str, name: &str, link: &str) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: "Passwort zurücksetzen".into(),
            body: format!(
                "Hallo {name},\n\nüber diesen Link setzt du ein neues Passwort:\n{link}\n\nDer Link gilt 1 Stunde. Danach sind alle Sitzungen abgemeldet. Wenn du das nicht angefordert hast, ignoriere diese Mail.\n"
            ),
        }
    } else {
        Mail {
            subject: "Reset your password".into(),
            body: format!(
                "Hello {name},\n\nset a new password with this link:\n{link}\n\nThe link is valid for 1 hour. All sessions are signed out afterwards. If you did not ask for this, ignore this mail.\n"
            ),
        }
    }
}

/// Staff answered a support ticket.
pub fn ticket_answered_mail(locale: &str, name: &str, subject: &str, link: &str) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: format!("Antwort auf dein Ticket: {subject}"),
            body: format!(
                "Hallo {name},\n\ndas Team hat auf dein Ticket „{subject}“ geantwortet:\n{link}\n\nAntworte bitte dort, nicht auf diese Mail.\n"
            ),
        }
    } else {
        Mail {
            subject: format!("Reply to your ticket: {subject}"),
            body: format!(
                "Hello {name},\n\nthe team replied to your ticket \"{subject}\":\n{link}\n\nPlease answer there, not to this mail.\n"
            ),
        }
    }
}

/// Sent to the old address after an account was deleted (by its owner or by staff on request).
pub fn account_deleted_mail(locale: &str, name: &str) -> Mail {
    if locale.starts_with("de") {
        Mail {
            subject: "Dein Konto wurde gelöscht".into(),
            body: format!(
                "Hallo {name},\n\ndein Web-Konto wurde gelöscht: Anmeldung, E-Mail-Adresse, Verknüpfungen, Tickets und wartende Inbox-Einträge sind entfernt.\nBuchungen, Sicherheitsprotokoll und Vote-Verlauf bleiben ohne Bezug zu dir erhalten.\nDeine Spielkonten im Spiel selbst sind davon nicht betroffen.\n\nWar das nicht deine Absicht, melde dich beim Team.\n"
            ),
        }
    } else {
        Mail {
            subject: "Your account was deleted".into(),
            body: format!(
                "Hello {name},\n\nyour web account was deleted: sign-in, e-mail address, links, tickets and waiting inbox entries are gone.\nBookings, the security log and the vote history stay without a link to you.\nYour game accounts in the game itself are not affected.\n\nIf you did not mean to do this, contact the team.\n"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn passwords_only_over_tls() {
        assert!(super::encrypted("smtps://resend@smtp.resend.com:465"));
        assert!(super::encrypted(
            "smtp://resend@smtp.resend.com:587?tls=required"
        ));
        assert!(!super::encrypted("smtp://resend@smtp.resend.com:587"));
        assert!(!super::encrypted("smtp://x@y:587?tls=opportunistic"));
    }
}
