// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test support (feature `test-support`, and this crate's own tests): the
//! in-process transport over `kiseki_printer::LocalClient`, so that a
//! test drives a simulated daemon in virtual time exactly as the client
//! drives the Unix socket.

use crate::client::{Res, Transport};
use kiseki_api::{Call, Hello, ServerMessage};
use kiseki_printer::LocalClient;
use kiseki_time::Clock;
use std::collections::VecDeque;
use std::time::Duration;

/// A [`Transport`] over an in-process client of a daemon.
pub struct Local {
    c: LocalClient,
    notes: VecDeque<ServerMessage>,
    /// The hello, handed out first.
    hello: Option<Hello>,
}

impl Local {
    /// Over `c`; its hello is the first message (`None`: no hello is
    /// ever sent, as a daemon that does not answer).
    pub fn new(c: LocalClient, hello: Option<Hello>) -> Local {
        Local {
            c,
            notes: VecDeque::new(),
            hello,
        }
    }

    /// Over `c`, with the daemon's own hello.
    pub fn with_hello(c: LocalClient) -> Local {
        let hello = c.hello();
        Local::new(c, hello)
    }
}

impl Transport for Local {
    fn send(&mut self, call: &Call) -> Res<u64> {
        Ok(self.c.send(call.clone()))
    }
    fn poll(&mut self, wait: Duration) -> Res<Option<ServerMessage>> {
        if self.notes.is_empty() && self.hello.is_some() {
            self.notes.extend(
                self.c
                    .take_notifications()
                    .into_iter()
                    .map(ServerMessage::Notification),
            );
        }
        if let Some(m) = self.notes.pop_front() {
            return Ok(Some(m));
        }
        if let Some(h) = self.hello.take() {
            return Ok(Some(ServerMessage::Hello(h)));
        }
        // Responses and notifications in the order the daemon sent them,
        // as the socket delivers them (a progress line said before an
        // answer is read before it).
        Ok(self.c.next_message(wait))
    }
    fn clock(&self) -> Clock {
        self.c.handle().clock().clone()
    }
}
