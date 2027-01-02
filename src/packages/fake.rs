use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

#[derive(Clone)]
pub(crate) struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Arc<[u8]>,
}

impl Reply {
    pub(crate) fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Arc::default(),
        }
    }

    pub(crate) fn json(body: impl Into<String>) -> Self {
        Self {
            body: body.into().into_bytes().into(),
            ..Self::status(200)
        }
        .header("content-type", "application/json")
    }

    pub(crate) fn bytes(body: Vec<u8>) -> Self {
        Self {
            body: body.into(),
            ..Self::status(200)
        }
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Conditions {
    pub(crate) chunk_delay: Duration,
    pub(crate) fail_once: bool,
    pub(crate) offline: bool,
}

#[derive(Default)]
struct Shared {
    conditions: Conditions,
    routes: HashMap<String, Reply>,
    #[cfg(test)]
    requests: Vec<String>,
    rejected: Option<String>,
    stopped: bool,
}

pub(crate) struct Fake {
    address: SocketAddr,
    shared: Arc<Mutex<Shared>>,
}

impl Fake {
    #[cfg(test)]
    pub(crate) fn start() -> Self {
        Self::serve(Conditions::default()).unwrap()
    }

    pub(crate) fn serve(conditions: Conditions) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Mutex::new(Shared {
            conditions,
            ..Shared::default()
        }));
        let serving = shared.clone();
        thread::Builder::new().spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                if serving.lock().unwrap().stopped {
                    break;
                }
                // Two owners (listener and handle) plus one per active connection.
                if Arc::strong_count(&serving) >= 2 + 16 {
                    continue;
                }
                let shared = serving.clone();
                let _ = thread::Builder::new().spawn(move || answer(stream, &shared));
            }
        })?;
        Ok(Self { address, shared })
    }

    pub(crate) fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub(crate) fn route(&self, target: &str, reply: Reply) {
        self.shared
            .lock()
            .unwrap()
            .routes
            .insert(target.to_owned(), reply);
    }

    #[cfg(test)]
    pub(crate) fn reject(&self, token: &str) {
        self.shared.lock().unwrap().rejected = Some(format!("authorization: Bearer {token}\r\n"));
    }

    #[cfg(test)]
    pub(crate) fn requests(&self) -> Vec<String> {
        self.shared.lock().unwrap().requests.clone()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.shared.lock().unwrap().stopped = true;
        // Wake accept even when the last client already disconnected.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(100));
    }
}

fn answer(mut stream: TcpStream, shared: &Mutex<Shared>) {
    let timeout = Some(Duration::from_secs(5));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    while !received.windows(4).any(|window| window == b"\r\n\r\n") {
        if received.len() >= 32768 {
            return;
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => received.extend_from_slice(&buffer[..read]),
        }
    }
    let head = String::from_utf8_lossy(&received).into_owned();
    let target = head
        .lines()
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .unwrap_or_default()
        .to_owned();
    let download = target.contains("/zipball/") || target.contains("/releases/assets/");
    let delay;
    let reply = {
        let mut shared = shared.lock().unwrap();
        let rejected = shared
            .rejected
            .as_ref()
            .is_some_and(|header| head.contains(header.as_str()));
        #[cfg(test)]
        shared.requests.push(head);
        let conditions = &mut shared.conditions;
        delay = conditions.chunk_delay;
        if rejected {
            Reply::status(401)
        } else if conditions.offline || (download && std::mem::take(&mut conditions.fail_once)) {
            Reply::status(503)
        } else {
            shared
                .routes
                .get(&target)
                .cloned()
                .unwrap_or_else(|| Reply::status(404))
        }
    };
    let mut response = format!("HTTP/1.1 {} Fake\r\n", reply.status);
    for (name, value) in &reply.headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        reply.body.len()
    ));
    let _ = stream.write_all(response.as_bytes());
    if download && !delay.is_zero() && reply.status == 200 {
        for chunk in reply.body.chunks(reply.body.len().div_ceil(40).max(1)) {
            if stream.write_all(chunk).is_err() {
                return;
            }
            thread::sleep(delay);
        }
    } else {
        let _ = stream.write_all(&reply.body);
    }
}
