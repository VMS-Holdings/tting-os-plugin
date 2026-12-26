//! The part of SMTP (RFC 5321) that sends one message.
use super::wire::{Wire, no_tls, split};
use super::{Box_, names};
use crate::net::Fail;
use crate::util::clip;
use base64::{Engine, engine::general_purpose::STANDARD};

struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn refused(&self) -> Fail {
        match self.code {
            530 | 535 => Fail::Auth,
            n => Fail::Said(clip(&format!("{n} {}", self.lines.join(" ")), 300)),
        }
    }

    fn want(self, codes: &[u16]) -> Result<Self, Fail> {
        if codes.contains(&self.code) {
            Ok(self)
        } else {
            Err(self.refused())
        }
    }
}

pub struct Smtp {
    wire: Wire,
    /// What the server can do, in capitals.
    can: Vec<String>,
}

impl Smtp {
    /// Connects and signs in.
    pub fn open(b: &Box_) -> Result<Self, Fail> {
        let (host, port) = split(&b.smtp, 465)?;
        let later = matches!(port, 25 | 587 | 2525);
        let mut s = Smtp {
            wire: Wire::open(&host, port, later)?,
            can: vec![],
        };
        s.reply()?.want(&[220])?;
        s.hello()?;
        if s.wire.open_to_all() {
            if !s.can.iter().any(|c| c == "STARTTLS") {
                return Err(no_tls());
            }
            s.run("STARTTLS")?.want(&[220])?;
            s.wire = s.wire.upgrade()?;
            s.hello()?;
        }
        let mut refused = None;
        for name in names(&b.address, &host) {
            match s.login(name, &b.password) {
                Ok(()) => return Ok(s),
                Err(e) => refused = refused.or(Some(e)),
            }
        }
        Err(refused.unwrap_or(Fail::Auth))
    }

    fn reply(&mut self) -> Result<Reply, Fail> {
        let mut lines = vec![];
        loop {
            let line = String::from_utf8_lossy(&self.wire.line()?).into_owned();
            let code = line
                .get(..3)
                .and_then(|c| c.parse().ok())
                .ok_or(Fail::Bad)?;
            lines.push(line.get(4..).unwrap_or_default().trim().to_string());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok(Reply { code, lines });
            }
        }
    }

    fn run(&mut self, command: &str) -> Result<Reply, Fail> {
        self.wire.send(format!("{command}\r\n").as_bytes())?;
        self.reply()
    }

    fn hello(&mut self) -> Result<(), Fail> {
        // An address literal: the name of this computer stays here.
        let r = self.run("EHLO [127.0.0.1]")?.want(&[250])?;
        self.can = r.lines.iter().map(|l| l.to_ascii_uppercase()).collect();
        Ok(())
    }

    fn login(&mut self, name: &str, password: &str) -> Result<(), Fail> {
        if password.is_empty() || password.contains('\0') {
            return Err(Fail::Auth);
        }
        let ways: Vec<&str> = self
            .can
            .iter()
            .filter_map(|c| c.strip_prefix("AUTH"))
            .flat_map(|c| c.split([' ', '=']))
            .collect();
        let r = if ways.contains(&"PLAIN") || !ways.contains(&"LOGIN") {
            let both = STANDARD.encode(format!("\0{name}\0{password}"));
            self.run(&format!("AUTH PLAIN {both}"))?
        } else {
            self.run("AUTH LOGIN")?.want(&[334])?;
            self.run(&STANDARD.encode(name))?.want(&[334])?;
            self.run(&STANDARD.encode(password))?
        };
        match r.code {
            235 => Ok(()),
            // A server out of order, not a wrong password.
            400..=499 => Err(r.refused()),
            _ => Err(Fail::Auth),
        }
    }

    /// `data`: headers and a body without lines that begin with a dot.
    pub fn send(&mut self, from: &str, to: &str, data: &str) -> Result<(), Fail> {
        self.run(&format!("MAIL FROM:<{from}>"))?.want(&[250])?;
        self.run(&format!("RCPT TO:<{to}>"))?.want(&[250, 251])?;
        self.run("DATA")?.want(&[354])?;
        self.run(&format!("{data}\r\n."))?.want(&[250])?;
        Ok(())
    }

    pub fn close(mut self) {
        let _ = self.wire.send(b"QUIT\r\n");
    }
}
