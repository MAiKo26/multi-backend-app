use std::sync::Arc;

use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Message};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};

use crate::config::SmtpConfig;

/// SMTP sender. When SMTP is not configured, links are logged instead so local development
/// (and tests) can still complete verification/password-reset flows.
#[derive(Clone)]
pub struct EmailSender {
    transport: Option<Arc<AsyncSmtpTransport<Tokio1Executor>>>,
    from: String,
    base_website_url: String,
}

impl EmailSender {
    pub fn new(smtp: &SmtpConfig, base_website_url: &str) -> Self {
        let transport = smtp.host.as_deref().and_then(|host| {
            let mut builder = match AsyncSmtpTransport::<Tokio1Executor>::relay(host) {
                Ok(builder) => builder,
                Err(error) => {
                    tracing::warn!(%error, "Invalid SMTP host; email sending disabled");
                    return None;
                }
            };
            builder = builder.port(smtp.port);
            if let (Some(user), Some(password)) = (&smtp.user, &smtp.password) {
                builder = builder.credentials(Credentials::new(user.clone(), password.clone()));
            }
            Some(Arc::new(builder.build()))
        });

        if transport.is_none() {
            tracing::info!("SMTP is not configured; emails will be logged to the console");
        }

        Self {
            transport,
            from: smtp.from.clone(),
            base_website_url: base_website_url.trim_end_matches('/').to_string(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.transport.is_some()
    }

    pub async fn send_verification_email(&self, to: &str, token: &str) {
        let link = format!(
            "{}/auth/email-confirmation/{}",
            self.base_website_url, token
        );
        let html = format!(
            "<div><div>Your verification link is:</div>\
             <a href=\"{link}\">{link}</a></div>"
        );
        self.send(to, "Verify your email", &html, &link).await;
    }

    pub async fn send_password_reset_email(&self, to: &str, token: &str) {
        let link = format!("{}/auth/password-reset/{}", self.base_website_url, token);
        let html = format!(
            "<p>Your password reset code is: <strong><a href=\"{link}\">{link}</a></strong></p>"
        );
        self.send(to, "Password Reset Code", &html, &link).await;
    }

    async fn send(&self, to: &str, subject: &str, html: &str, link: &str) {
        let Some(transport) = &self.transport else {
            tracing::warn!(
                to = %to,
                link = %link,
                "SMTP not configured; email not sent (link logged for development)"
            );
            return;
        };

        let (Ok(from), Ok(recipient)) = (self.from.parse::<Mailbox>(), to.parse::<Mailbox>())
        else {
            tracing::error!(to = %to, "Invalid from/to email address; email not sent");
            return;
        };

        let message = match Message::builder()
            .from(from)
            .to(recipient)
            .subject(subject)
            .header(ContentType::TEXT_HTML)
            .body(html.to_string())
        {
            Ok(message) => message,
            Err(error) => {
                tracing::error!(%error, "Failed to build email");
                return;
            }
        };

        match transport.send(message).await {
            Ok(_) => tracing::info!(to = %to, subject = %subject, "Email sent"),
            Err(error) => {
                tracing::error!(%error, to = %to, link = %link, "Failed to send email (link logged)");
            }
        }
    }
}
