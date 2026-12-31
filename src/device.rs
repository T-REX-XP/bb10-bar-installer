use crate::bar::Package;
use if_addrs::{IfAddr, get_if_addrs};
use openssl::hash::{Hasher, MessageDigest};
use openssl::sha::sha512;
use openssl::ssl::{SslConnector, SslMethod, SslOptions, SslStream, SslVerifyMode, SslVersion};
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

const REPLY_LIMIT: usize = 256 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const TLS_PORT: u16 = 443;
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const AUTO_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_DISCOVERY_CANDIDATES: usize = 8;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
const POLL_DELAY: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Handset {
    pub address: Ipv4Addr,
    pub model: String,
    pub version: String,
    pub fingerprint: String,
    protocol: u8,
    tls_port: u16,
}

fn local_address(value: &str) -> Result<Ipv4Addr, String> {
    value
        .trim()
        .parse::<Ipv4Addr>()
        .ok()
        .filter(|address| address.is_private() || address.is_link_local())
        .ok_or_else(|| "Enter the handset's private or link-local IPv4 address".into())
}

fn connect(address: Ipv4Addr, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&SocketAddr::from((address, port)), timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

fn tls_connector() -> Result<SslConnector, String> {
    let mut builder = SslConnector::builder(SslMethod::tls_client())
        .map_err(|_| "Cannot initialize handset TLS")?;
    // BB10 uses a self-signed certificate and may require TLS 1.0 or legacy RSA.
    // The local connector is used only for the selected handset. Verify the
    // approved DER fingerprint before sending any HTTPS request.
    builder.set_verify(SslVerifyMode::NONE);
    // BB10 terminates close-delimited CGI replies by closing TCP without a
    // TLS close_notify. Fixed-length, chunked and XML replies still have
    // their own completeness checks.
    builder.set_options(SslOptions::IGNORE_UNEXPECTED_EOF);
    builder
        .set_min_proto_version(Some(SslVersion::TLS1))
        .and_then(|_| builder.set_cipher_list("DEFAULT:@SECLEVEL=0"))
        .map_err(|_| "Cannot configure handset TLS")?;
    Ok(builder.build())
}

fn tls_connect(
    connector: &SslConnector,
    address: Ipv4Addr,
    port: u16,
    timeout: Duration,
) -> Result<SslStream<TcpStream>, String> {
    let stream = connect(address, port, timeout).map_err(|_| "Cannot connect to handset")?;
    tls_handshake(connector, address, stream)
}

fn tls_handshake<S: Read + Write>(
    connector: &SslConnector,
    address: Ipv4Addr,
    stream: S,
) -> Result<SslStream<S>, String> {
    let mut configuration = connector
        .configure()
        .map_err(|_| "Cannot configure handset TLS")?;
    configuration.set_verify_hostname(false);
    configuration
        .connect(&address.to_string(), stream)
        .map_err(|_| "Cannot establish handset TLS".into())
}

fn hex(bytes: &[u8], uppercase: bool) -> String {
    let digits = if uppercase {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(char::from(digits[(byte >> 4) as usize]));
        output.push(char::from(digits[(byte & 15) as usize]));
    }
    output
}

fn fingerprint(stream: &SslStream<impl Read + Write>) -> Result<String, String> {
    let certificate = stream
        .ssl()
        .peer_certificate()
        .ok_or("Handset did not provide a TLS certificate")?;
    let digest = certificate
        .digest(MessageDigest::sha256())
        .map_err(|_| "Cannot read handset TLS fingerprint")?;
    Ok(hex(&digest, false))
}

struct HttpReply {
    status: u16,
    cookies: Vec<(String, String)>,
    payload: Vec<u8>,
}

fn read_http(stream: impl Read) -> Result<HttpReply, String> {
    let mut reader = BufReader::new(stream);
    let mut header = Vec::new();
    loop {
        let remaining = HEADER_LIMIT.saturating_sub(header.len());
        if remaining == 0
            || reader
                .by_ref()
                .take(remaining as u64)
                .read_until(b'\n', &mut header)
                .map_err(|_| "Cannot read handset HTTP response")?
                == 0
        {
            return Err("Invalid or oversized handset HTTP header".into());
        }
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut headers);
    if !matches!(response.parse(&header), Ok(httparse::Status::Complete(_))) {
        return Err("Invalid handset HTTP response".into());
    }
    let status = response.code.ok_or("Missing handset HTTP status")?;
    let mut cookies = Vec::new();
    let mut length = None;
    let mut chunked = false;
    for field in response.headers {
        if field.name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err("Ambiguous handset HTTP response length".into());
            }
            length = Some(
                std::str::from_utf8(field.value)
                    .ok()
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .ok_or("Invalid handset HTTP response length")?,
            );
        } else if field.name.eq_ignore_ascii_case("Transfer-Encoding") {
            if chunked || !field.value.eq_ignore_ascii_case(b"chunked") {
                return Err("Unsupported handset HTTP response encoding".into());
            }
            chunked = true;
        } else if field.name.eq_ignore_ascii_case("Set-Cookie") {
            if let Some(cookie) = read_cookie(field.value) {
                cookies.push(cookie);
            }
        }
    }
    if chunked && length.is_some() {
        return Err("Ambiguous handset HTTP response framing".into());
    }
    let mut payload = Vec::new();
    if chunked {
        read_chunked(&mut reader, &mut payload)?;
    } else if let Some(length) = length {
        if length > REPLY_LIMIT {
            return Err("Handset reply is too large".into());
        }
        payload.resize(length, 0);
        reader
            .read_exact(&mut payload)
            .map_err(|_| "Incomplete handset reply")?;
    } else {
        reader
            .take((REPLY_LIMIT + 1) as u64)
            .read_to_end(&mut payload)
            .map_err(|_| "Cannot read handset reply")?;
        if payload.len() > REPLY_LIMIT {
            return Err("Handset reply is too large".into());
        }
    }
    Ok(HttpReply {
        status,
        cookies,
        payload,
    })
}

fn read_cookie(header: &[u8]) -> Option<(String, String)> {
    let header = std::str::from_utf8(header).ok()?;
    let (name, value) = header.split(';').next()?.trim().split_once('=')?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte))
        || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return None;
    }
    Some((name.into(), value.into()))
}

fn read_chunked(reader: &mut impl BufRead, output: &mut Vec<u8>) -> Result<(), String> {
    let mut line = Vec::new();
    loop {
        line.clear();
        (&mut *reader)
            .take(1024)
            .read_until(b'\n', &mut line)
            .map_err(|_| "Cannot read handset HTTP chunk")?;
        let size = line
            .strip_suffix(b"\r\n")
            .and_then(|line| line.split(|&byte| byte == b';').next())
            .and_then(|value| std::str::from_utf8(value).ok())
            .and_then(|value| usize::from_str_radix(value, 16).ok())
            .ok_or("Invalid handset HTTP chunk")?;
        if size == 0 {
            let mut trailer_size = 0;
            loop {
                line.clear();
                (&mut *reader)
                    .take((HEADER_LIMIT - trailer_size) as u64)
                    .read_until(b'\n', &mut line)
                    .map_err(|_| "Cannot read handset HTTP chunk trailer")?;
                trailer_size += line.len();
                if !line.ends_with(b"\r\n") {
                    return Err("Invalid handset HTTP chunk trailer".into());
                }
                if line == b"\r\n" {
                    return Ok(());
                }
            }
        }
        if size > REPLY_LIMIT - output.len() {
            return Err("Handset reply is too large".into());
        }
        let start = output.len();
        output.resize(start + size, 0);
        let mut delimiter = [0; 2];
        reader
            .read_exact(&mut output[start..])
            .and_then(|_| reader.read_exact(&mut delimiter))
            .map_err(|_| "Incomplete handset HTTP chunk")?;
        if delimiter != *b"\r\n" {
            return Err("Invalid handset HTTP chunk".into());
        }
    }
}

struct RequestBody<'a> {
    reader: &'a mut dyn Read,
    size: u64,
    content_type: &'static str,
    report: Option<&'a mut dyn FnMut(u8)>,
}

impl RequestBody<'_> {
    fn write_to(self, stream: &mut impl Write) -> io::Result<u64> {
        let mut reader = self.reader.take(self.size);
        let Some(report) = self.report else {
            return io::copy(&mut reader, stream);
        };
        let mut sent = 0;
        let mut last_percent = 0;
        let mut buffer = [0; 32 * 1024];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                return Ok(sent);
            }
            stream.write_all(&buffer[..count])?;
            sent += count as u64;
            let percent = (u128::from(sent) * 100 / u128::from(self.size)) as u8;
            if percent != last_percent {
                report(percent);
                last_percent = percent;
            }
        }
    }
}

fn send_http(
    mut stream: impl Read + Write,
    address: Ipv4Addr,
    endpoint: &str,
    body: Option<RequestBody<'_>>,
    cookies: &BTreeMap<String, String>,
) -> Result<HttpReply, String> {
    let method = if body.is_some() { "POST" } else { "GET" };
    let mut header = format!(
        "{method} /cgi-bin/{endpoint} HTTP/1.1\r\nHost: {address}\r\n\
         User-Agent: QNXWebClient/1.0\r\nAccept-Encoding: identity\r\nConnection: close\r\n"
    );
    if let Some(body) = &body {
        header.push_str(&format!(
            "Content-Type: application/{}\r\nContent-Length: {}\r\n",
            body.content_type, body.size
        ));
    } else {
        header.push_str("Content-Type: application/x-www-form-urlencoded\r\n");
    }
    if !cookies.is_empty() {
        let cookie = cookies
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        header.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    header.push_str("\r\n");
    stream
        .write_all(header.as_bytes())
        .map_err(|_| "Cannot send handset request")?;
    if let Some(body) = body {
        let size = body.size;
        let count = body
            .write_to(&mut stream)
            .map_err(|_| "Cannot send handset request body")?;
        if count != size {
            return Err("Incomplete handset request body".into());
        }
    }
    stream.flush().map_err(|_| "Cannot send handset request")?;
    read_http(stream)
}

fn xml_document(payload: &[u8]) -> Result<Document<'_>, String> {
    let xml = std::str::from_utf8(payload).map_err(|_| "Invalid handset reply encoding")?;
    Document::parse(xml.trim_start_matches('\u{feff}')).map_err(|_| "Invalid handset reply".into())
}

fn reply_element<'a, 'input>(document: &'a Document<'input>) -> Result<Node<'a, 'input>, String> {
    let root = document.root_element();
    let mut elements = root
        .children()
        .filter(|child| child.is_element() && !child.has_tag_name("Rev"));
    let element = elements.next().ok_or("Missing handset reply element")?;
    if !root.has_tag_name("RimTabletResponse") || elements.next().is_some() {
        return Err("Invalid handset reply envelope".into());
    }
    Ok(element)
}

fn field<'a>(element: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let mut matching = element.children().filter(|child| child.has_tag_name(name));
    let value = matching.next()?.text();
    if matching.next().is_some() {
        return None;
    }
    value
}

pub fn probe(address: &str) -> Result<Handset, String> {
    let address = local_address(address)?;
    probe_address(address, &tls_connector()?, PROBE_TIMEOUT)
}

/// Check a small number of plausible USB peers without initiating login.
pub fn discover() -> Result<Vec<Handset>, String> {
    let interfaces =
        get_if_addrs().map_err(|error| format!("Cannot list local network interfaces: {error}"))?;
    let candidates = discovery_candidates(interfaces.iter().filter_map(|interface| {
        let IfAddr::V4(address) = &interface.addr else {
            return None;
        };
        Some((interface.name.as_str(), address.ip, address.netmask))
    }));
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let connector = tls_connector()?;
    thread::scope(|scope| {
        let mut probes = Vec::new();
        for address in candidates {
            let connector = &connector;
            let probe = thread::Builder::new()
                .spawn_scoped(scope, move || {
                    probe_address(address, connector, AUTO_PROBE_TIMEOUT)
                })
                .map_err(|error| format!("Cannot start handset discovery: {error}"))?;
            probes.push(probe);
        }
        let mut devices = Vec::new();
        for probe in probes {
            if let Ok(Ok(handset)) = probe.join() {
                devices.push(handset);
            }
        }
        Ok(devices)
    })
}

fn discovery_candidates<'a>(
    addresses: impl IntoIterator<Item = (&'a str, Ipv4Addr, Ipv4Addr)>,
) -> Vec<Ipv4Addr> {
    let addresses: Vec<_> = addresses.into_iter().collect();
    let own_addresses: BTreeSet<_> = addresses.iter().map(|(_, ip, _)| *ip).collect();
    let mut ranked = BTreeSet::new();
    let has_link_local = addresses.iter().any(|(_, ip, _)| ip.is_link_local());
    for (name, ip, netmask) in addresses {
        let name = name.to_ascii_lowercase();
        let usb = name.contains("blackberry")
            || name.contains("rndis")
            || name.contains("remote ndis")
            || name.starts_with("usb")
            || name.contains("usb ethernet");
        if !(ip.is_link_local() || (usb && ip.is_private())) {
            continue;
        }
        if let Some(peer) = adjacent_peer(ip, netmask)
            && !own_addresses.contains(&peer)
        {
            ranked.insert((!usb, peer));
        }
    }
    if has_link_local {
        // Windows often calls the BlackBerry adapter "Local Area Connection".
        // Its APIPA host address is not necessarily adjacent to the handset's
        // usual USB address, so try those known peers as well.
        for last in 1..=3 {
            let peer = Ipv4Addr::new(169, 254, 0, last);
            if !own_addresses.contains(&peer) {
                ranked.insert((false, peer));
            }
        }
    }
    let mut seen = BTreeSet::new();
    ranked
        .into_iter()
        .filter_map(|(_, address)| seen.insert(address).then_some(address))
        .take(MAX_DISCOVERY_CANDIDATES)
        .collect()
}

fn adjacent_peer(ip: Ipv4Addr, netmask: Ipv4Addr) -> Option<Ipv4Addr> {
    // Sachesi assumes the handset has the preceding address, with .128 as
    // the handset candidate when the host ends in .1.
    let [a, b, c, last] = ip.octets();
    let preceding = last.checked_sub(1)?;
    let peer = Ipv4Addr::new(a, b, c, if preceding == 0 { 128 } else { preceding });
    let mask = u32::from(netmask);
    let network = u32::from(ip) & mask;
    let peer_number = u32::from(peer);
    let host_mask = !mask;
    if mask == 0
        || peer_number & mask != network
        || host_mask == 0
        || (host_mask > 1 && (peer_number == network || peer_number == (network | host_mask)))
    {
        return None;
    }
    Some(peer)
}

struct ProbeStream {
    stream: TcpStream,
    deadline: Instant,
}

impl ProbeStream {
    fn connect(address: Ipv4Addr, port: u16, timeout: Duration) -> io::Result<Self> {
        let deadline = Instant::now() + timeout;
        let stream = connect(address, port, timeout)?;
        Ok(Self { stream, deadline })
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|timeout| !timeout.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

impl Read for ProbeStream {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(data)
    }
}

impl Write for ProbeStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn probe_address(
    address: Ipv4Addr,
    connector: &SslConnector,
    timeout: Duration,
) -> Result<Handset, String> {
    let stream = ProbeStream::connect(address, 80, timeout)
        .map_err(|_| "Cannot connect to handset discovery")?;
    let response = send_http(stream, address, "discovery.cgi", None, &BTreeMap::new())?;
    if response.status != 200 {
        return Err(format!(
            "Handset discovery returned HTTP {}",
            response.status
        ));
    }
    let document = xml_document(&response.payload)?;
    let info = reply_element(&document)?;
    if !info.has_tag_name("DeviceCharacteristics") {
        return Err("This address did not identify a BB10 handset".into());
    }
    let protocol_version = |name| {
        field(info, name)
            .unwrap_or("2")
            .trim()
            .parse::<u8>()
            .map_err(|_| "Invalid handset protocol version")
    };
    let minimum = protocol_version("MinSupportedProtocolVersion")?;
    let protocol = protocol_version("MaxSupportedProtocolVersion")?.min(3);
    if protocol < minimum.max(2)
        || field(info, "OsType") == Some("BlackBerry PlayBook OS")
        || field(info, "OobeCompleted") == Some("0")
    {
        return Err("Unsupported handset or incomplete device setup".into());
    }
    let model = field(info, "ModelName")
        .or_else(|| field(info, "SystemMachine"))
        .unwrap_or("BB10 handset")
        .chars()
        .take(80)
        .collect();
    let version = field(info, "PlatformVersion")
        .unwrap_or_default()
        .chars()
        .take(40)
        .collect();
    let stream = ProbeStream::connect(address, TLS_PORT, timeout)
        .map_err(|_| "Cannot connect to handset")?;
    let stream = tls_handshake(connector, address, stream)?;
    Ok(Handset {
        address,
        model,
        version,
        protocol,
        tls_port: TLS_PORT,
        fingerprint: fingerprint(&stream)?,
    })
}

fn latin1(text: &str) -> Option<Vec<u8>> {
    text.chars()
        .map(|character| u8::try_from(character as u32).ok())
        .collect()
}

fn decode_hex(input: &str) -> Option<Vec<u8>> {
    let input = input.trim();
    if input.len() % 2 != 0 || !input.is_ascii() {
        return None;
    }
    (0..input.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&input[index..index + 2], 16).ok())
        .collect()
}

fn challenge_response(password: &[u8], salt: &[u8], challenge: &[u8], iterations: u32) -> String {
    let mut digest = password.to_vec();
    let mut input = Vec::new();
    for prefix in [b"".as_slice(), challenge] {
        digest.splice(0..0, prefix.iter().copied());
        for index in 0..iterations {
            input.clear();
            input.extend_from_slice(&index.to_le_bytes());
            input.extend_from_slice(salt);
            input.extend_from_slice(&digest);
            digest.clear();
            digest.extend_from_slice(&sha512(&input));
        }
    }
    hex(&digest, true)
}

struct InstallError {
    message: String,
    rejected: bool,
}

impl From<String> for InstallError {
    fn from(message: String) -> Self {
        Self {
            message,
            rejected: false,
        }
    }
}

impl From<&str> for InstallError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl InstallError {
    fn rejection(message: &str) -> Self {
        Self {
            message: message.into(),
            rejected: true,
        }
    }
}

struct Device {
    handset: Handset,
    connector: SslConnector,
    cookies: BTreeMap<String, String>,
}

impl Device {
    fn new(handset: Handset) -> Result<Self, InstallError> {
        Ok(Self {
            handset,
            connector: tls_connector()?,
            cookies: BTreeMap::new(),
        })
    }

    fn request(
        &mut self,
        endpoint: &str,
        body: Option<RequestBody<'_>>,
        timeout: Duration,
    ) -> Result<HttpReply, InstallError> {
        let address = self.handset.address;
        let stream = tls_connect(&self.connector, address, self.handset.tls_port, timeout)?;
        let actual = fingerprint(&stream)?;
        let expected = &self.handset.fingerprint;
        if actual.len() != expected.len()
            || !openssl::memcmp::eq(actual.as_bytes(), expected.as_bytes())
        {
            return Err("Handset certificate changed".into());
        }
        let reply = send_http(stream, address, endpoint, body, &self.cookies)?;
        self.cookies.extend(reply.cookies.iter().cloned());
        Ok(reply)
    }

    fn authenticate(
        &mut self,
        ask_password: impl FnOnce() -> Option<String>,
    ) -> Result<(), InstallError> {
        let refused = || {
            InstallError::rejection(
                "Handset refused login. Check the phone before another attempt.",
            )
        };
        let version = self.handset.protocol;
        let reply = self.request(
            &format!("login.cgi?request_version={version}"),
            None,
            REQUEST_TIMEOUT,
        )?;
        if reply.status != 200 {
            return Err(refused());
        }
        let document = xml_document(&reply.payload)?;
        let reply = reply_element(&document)?;
        if !reply.has_tag_name("AuthChallenge") {
            return validate_auth(reply).ok_or_else(refused);
        }
        if has_error(reply) {
            return Err(refused());
        }
        let invalid = "Invalid handset authentication challenge";
        let iterations = field(reply, "ICount")
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|count| (1..=100_000).contains(count))
            .ok_or(invalid)?;
        let salt = field(reply, "Salt")
            .and_then(decode_hex)
            .filter(|value| (1..=128).contains(&value.len()))
            .ok_or(invalid)?;
        let challenge = field(reply, "Challenge")
            .and_then(latin1)
            .filter(|value| (1..=512).contains(&value.len()))
            .ok_or(invalid)?;
        let password = ask_password()
            .filter(|password| !password.is_empty())
            .ok_or("Installation canceled. The handset requested a password.")?;
        let password =
            latin1(&password).ok_or("This handset protocol cannot encode that password")?;
        let proof = challenge_response(&password, &salt, &challenge, iterations);
        let reply = self.request(
            &format!("login.cgi?challenge_data={proof}&request_version={version}"),
            None,
            REQUEST_TIMEOUT,
        )?;
        if reply.status != 200 {
            return Err(refused());
        }
        let document = xml_document(&reply.payload)?;
        validate_auth(reply_element(&document)?).ok_or_else(refused)
    }

    fn update(
        &mut self,
        expected: &str,
        mut form: &[u8],
        timeout: Duration,
    ) -> Result<Update, InstallError> {
        let size = form.len() as u64;
        let reply = self.request(
            "update.cgi",
            Some(RequestBody {
                reader: &mut form,
                size,
                content_type: "x-www-form-urlencoded",
                report: None,
            }),
            timeout,
        )?;
        parse_update(&reply, expected)
    }

    fn installed_versions(
        &mut self,
        packages: &[Package],
    ) -> Result<BTreeMap<String, [u32; 4]>, InstallError> {
        let query = b"Get%20Dynamic%20Properties=Get%20Dynamic%20Properties";
        let reply = self.request(
            "dynamicProperties.cgi",
            Some(RequestBody {
                reader: &mut query.as_slice(),
                size: query.len() as u64,
                content_type: "x-www-form-urlencoded",
                report: None,
            }),
            REQUEST_TIMEOUT,
        )?;
        if reply.status != 200 {
            return Err("Handset refused to list installed packages".into());
        }
        let document = xml_document(&reply.payload)?;
        let inventory = reply_element(&document)?;
        if !inventory.has_tag_name("DynamicProperties")
            || has_error(inventory)
            || !inventory
                .descendants()
                .any(|node| node.has_tag_name("DeviceSoftware"))
        {
            return Err("Handset did not provide an installed-package inventory".into());
        }
        let mut installed = BTreeMap::new();
        for app in inventory
            .descendants()
            .filter(|node| node.has_tag_name("Application"))
        {
            if let Some(id) = field(app, "PackageId").map(str::trim)
                && packages.iter().any(|package| package.package_id == id)
            {
                let version = field(app, "PackageVersion")
                    .and_then(package_version)
                    .ok_or("Handset returned an invalid installed package version")?;
                installed
                    .entry(id.to_owned())
                    .and_modify(|stored: &mut [u32; 4]| {
                        *stored = (*stored).max(version);
                    })
                    .or_insert(version);
            }
        }
        Ok(installed)
    }

    fn upload(
        &mut self,
        body: &mut File,
        size: u64,
        report: &mut dyn FnMut(u8),
    ) -> Result<(), InstallError> {
        let reply = self.request(
            "update.cgi?type=bar",
            Some(RequestBody {
                reader: body,
                size,
                content_type: "octet-stream",
                report: Some(report),
            }),
            UPLOAD_TIMEOUT,
        )?;
        parse_update(&reply, "UpdateSend")?;
        Ok(())
    }
}

fn package_version(value: &str) -> Option<[u32; 4]> {
    let mut version = [0; 4];
    for (index, part) in value.trim().split('.').enumerate() {
        *version.get_mut(index)? = part.parse().ok()?;
    }
    Some(version)
}

fn has_error(reply: Node<'_, '_>) -> bool {
    reply
        .descendants()
        .any(|child| child.has_tag_name("Error") || child.has_tag_name("ErrorDescription"))
}

fn validate_auth(reply: Node<'_, '_>) -> Option<()> {
    (reply.has_tag_name("Auth")
        && !has_error(reply)
        && matches!(
            field(reply, "Status").map(str::trim),
            Some("Success" | "Granted")
        ))
    .then_some(())
}

struct Update {
    status: String,
    progress: Option<u8>,
}

fn parse_update(reply: &HttpReply, expected: &str) -> Result<Update, InstallError> {
    let item = xml_document(&reply.payload).and_then(|document| {
        let element = reply_element(&document)?;
        let status = field(element, "Status").unwrap_or_default().trim();
        Ok((
            has_error(element) || matches!(status, "Error" | "Denied" | "Failed"),
            element.has_tag_name(expected),
            Update {
                status: status.into(),
                progress: field(element, "Progress")
                    .and_then(|text| text.trim().parse::<u8>().ok())
                    .filter(|value| *value <= 100),
            },
        ))
    });
    if let Ok((true, _, _)) = item {
        return Err(InstallError::rejection("Handset rejected the update"));
    }
    if reply.status != 200 {
        return Err(format!("Handset returned HTTP {}", reply.status).into());
    }
    let (_, matched, update) = item?;
    if !matched {
        return Err(format!("Expected handset reply {expected}").into());
    }
    Ok(update)
}

fn stage(package: &Package) -> Result<File, InstallError> {
    let mut source = File::open(&package.path).map_err(|_| "Cannot open selected BAR")?;
    let mut snapshot = tempfile::tempfile().map_err(|_| "Cannot stage selected BAR")?;
    let count = io::copy(&mut source, &mut snapshot).map_err(|_| "Cannot stage selected BAR")?;
    snapshot.rewind().map_err(|_| "Cannot read staged BAR")?;
    let mut hasher =
        Hasher::new(MessageDigest::sha256()).map_err(|_| "Cannot hash selected BAR")?;
    io::copy(&mut snapshot, &mut hasher).map_err(|_| "Cannot hash selected BAR")?;
    let digest = hasher.finish().map_err(|_| "Cannot hash selected BAR")?;
    if count != package.size || !openssl::memcmp::eq(&digest, &package.sha256) {
        let name = package
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        return Err(format!("{name} changed. Refresh the package folder and try again.").into());
    }
    snapshot.rewind().map_err(|_| "Cannot read staged BAR")?;
    Ok(snapshot)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InstallEvent {
    Message(String),
    Uploading(u8),
    Installing(u8),
}

impl From<&str> for InstallEvent {
    fn from(message: &str) -> Self {
        Self::Message(message.into())
    }
}

pub fn install(
    handset: Handset,
    ask_password: impl FnOnce() -> Option<String>,
    packages: &[Package],
    reinstall_same_version: bool,
    mut emit: impl FnMut(Option<usize>, InstallEvent),
) -> Result<(), String> {
    let mut submitted = Vec::new();
    let mut skipped = BTreeSet::new();
    let mut current = None;
    let mut update_started = false;
    let result = (|| -> Result<(), InstallError> {
        if packages.is_empty() {
            return Err("Select at least one BAR".into());
        }
        let mut device = Device::new(handset)?;
        emit(None, "Authenticating with handset…".into());
        device.authenticate(ask_password)?;
        emit(None, "Checking installed versions…".into());
        let installed = device.installed_versions(packages)?;
        let mut staged = Vec::new();
        let mut total = 0_u64;
        for (index, package) in packages.iter().enumerate() {
            let version =
                package_version(&package.version).ok_or("BAR has an invalid package version")?;
            if installed.get(&package.package_id).is_some_and(|present| {
                *present > version || (*present == version && !reinstall_same_version)
            }) {
                skipped.insert(index);
                emit(
                    Some(index),
                    if installed[&package.package_id] == version {
                        "Already installed".into()
                    } else {
                        "Newer version installed".into()
                    },
                );
            } else {
                total = total
                    .checked_add(package.size)
                    .ok_or("Selected BARs are too large")?;
                staged.push((index, package, stage(package)?));
            }
        }
        if staged.is_empty() {
            return Ok(());
        }
        update_started = true;
        device.update(
            "UpdateStart",
            format!("mode=bar&size={total}").as_bytes(),
            REQUEST_TIMEOUT,
        )?;
        for (index, package, mut body) in staged {
            current = Some(index);
            submitted.push(index);
            emit(Some(index), InstallEvent::Uploading(0));
            device.upload(&mut body, package.size, &mut |percent| {
                emit(Some(index), InstallEvent::Uploading(percent));
            })?;
            emit(Some(index), "Waiting for handset…".into());
            let deadline = Instant::now() + INSTALL_TIMEOUT;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err("Timed out waiting for installation".into());
                }
                let update =
                    device.update("UpdateProgress", b"", remaining.min(REQUEST_TIMEOUT))?;
                match update.status.as_str() {
                    "Success" => break,
                    "InProgress" => {
                        let event = update
                            .progress
                            .map_or_else(|| "Installing…".into(), InstallEvent::Installing);
                        emit(Some(index), event);
                        thread::sleep(POLL_DELAY);
                    }
                    _ => return Err("Handset returned an unrecognized progress status".into()),
                }
            }
            emit(Some(index), "Device accepted".into());
            current = None;
        }
        let update = device.update("UpdateEnd", b"status=success", REQUEST_TIMEOUT)?;
        if !matches!(update.status.as_str(), "" | "Success") {
            return Err("Handset did not confirm batch completion".into());
        }
        Ok(())
    })();

    if let Err(error) = result {
        for &index in &submitted {
            let label = if current == Some(index) && error.rejected {
                "Rejected"
            } else {
                "Unconfirmed"
            };
            emit(Some(index), label.into());
        }
        for index in (0..packages.len())
            .filter(|index| !submitted.contains(index) && !skipped.contains(index))
        {
            emit(Some(index), "Not submitted".into());
        }
        let message = if update_started {
            format!(
                "{}. Check the handset before retrying.",
                error.message.trim_end_matches('.')
            )
        } else {
            error.message
        };
        emit(None, InstallEvent::Message(message.clone()));
        return Err(message);
    }
    let count = submitted.len();
    for index in submitted {
        emit(Some(index), "Installed".into());
    }
    emit(
        None,
        InstallEvent::Message(if skipped.is_empty() {
            format!("Installed {count} package(s)")
        } else {
            format!("Installed {count} · Skipped {}", skipped.len())
        }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openssl::asn1::Asn1Time;
    use openssl::bn::BigNum;
    use openssl::pkey::PKey;
    use openssl::rsa::Rsa;
    use openssl::sha::sha256;
    use openssl::ssl::{Ssl, SslContext, SslContextBuilder};
    use openssl::x509::{X509, X509NameBuilder};
    use std::net::TcpListener;

    #[test]
    fn limits_discovery_to_local_ipv4() {
        for address in ["169.254.0.1", "10.0.0.1", "172.16.0.1", "192.168.9.1"] {
            assert!(local_address(address).is_ok(), "{address}");
        }
        for address in [
            "1.1.1.1",
            "127.0.0.1",
            "::1",
            "localhost",
            "https://10.0.0.1",
        ] {
            assert!(local_address(address).is_err(), "{address}");
        }
    }

    #[test]
    fn suggests_only_adjacent_usb_or_link_local_peers() {
        let standard = Ipv4Addr::new(255, 255, 255, 0);
        let small_subnet = Ipv4Addr::new(255, 255, 255, 240);
        let host_only = Ipv4Addr::BROADCAST;
        let ip = Ipv4Addr::new;
        let candidates = discovery_candidates([
            ("Ethernet", ip(192, 168, 1, 16), standard),
            ("Ethernet", ip(169, 254, 5, 65), standard),
            ("BlackBerry", ip(169, 254, 5, 65), standard),
            ("BlackBerry", ip(172, 16, 3, 5), standard),
            ("USB NIC", ip(172, 16, 3, 1), standard),
            ("usb0", ip(10, 0, 3, 1), small_subnet),
            ("usb1", ip(10, 0, 4, 10), host_only),
            ("usb2", ip(169, 254, 6, 40), standard),
            ("Ethernet", ip(169, 254, 6, 39), host_only),
            ("wlan0", ip(169, 254, 7, 42), standard),
            ("usb3", ip(8, 8, 8, 8), standard),
            ("lo", ip(127, 0, 0, 1), standard),
        ]);
        assert_eq!(
            candidates,
            [
                ip(169, 254, 0, 1),
                ip(169, 254, 0, 2),
                ip(169, 254, 0, 3),
                ip(169, 254, 5, 64),
                ip(172, 16, 3, 4),
                ip(172, 16, 3, 128),
                ip(169, 254, 7, 41),
            ],
        );
    }

    #[test]
    fn caps_shortlist_and_prioritizes_named_usb() {
        let standard = Ipv4Addr::new(255, 255, 255, 0);
        let link_local = (0..20).map(|index| ("eth0", Ipv4Addr::new(169, 254, index, 2), standard));
        let named = ("Remote NDIS", Ipv4Addr::new(192, 168, 50, 5), standard);
        let candidates = discovery_candidates(link_local.chain([named]));
        assert_eq!(candidates.len(), MAX_DISCOVERY_CANDIDATES);
        assert_eq!(candidates[0], Ipv4Addr::new(169, 254, 0, 1));
        assert!(candidates.contains(&Ipv4Addr::new(192, 168, 50, 4)));
    }

    #[test]
    fn password_proof_matches_known_vector() {
        let proof = challenge_response(b"demo", &[0x12, 0x34], b"xyz", 2);
        assert_eq!(
            proof,
            "5FC1923CBA706E2CDBA6E6BD6085978B3A0218FDE017B976D4A34213CBA731B1B\
             ECBACFB356C7FD5B5BF65D0C11ECA58640114A24E72D708A8B1ACD6169F3D88"
        );
        assert_eq!(latin1("café"), Some(b"caf\xe9".to_vec()));
        assert_eq!(latin1("日"), None);
    }

    #[test]
    fn parses_fixed_length_and_chunked_responses() {
        let fixed = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nSet-Cookie: id=a; Secure\r\n\r\nxyz";
        let response = read_http(&fixed[..]).expect("fixed length");
        assert_eq!(response.status, 200);
        assert_eq!(response.cookies, vec![("id".into(), "a".into())]);
        assert_eq!(response.payload, b"xyz");
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                        1\r\nx\r\n2\r\nyz\r\n0\r\n\r\n";
        assert_eq!(read_http(&chunked[..]).expect("chunked").payload, b"xyz");
        assert!(read_http(&chunked[..chunked.len() - 2]).is_err());
        let both = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert!(read_http(&both[..]).is_err());
    }

    #[test]
    fn reports_only_bytes_written_during_upload() {
        struct InterruptedUpload(bool);

        impl Write for InterruptedUpload {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                if self.0 {
                    return Err(io::Error::from(io::ErrorKind::BrokenPipe));
                }
                self.0 = true;
                Ok(data.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let bytes = vec![0; 64 * 1024];
        let mut reader = bytes.as_slice();
        let mut progress = Vec::new();
        let mut report = |percent| progress.push(percent);
        let body = RequestBody {
            reader: &mut reader,
            size: bytes.len() as u64,
            content_type: "octet-stream",
            report: Some(&mut report),
        };
        assert!(body.write_to(&mut InterruptedUpload(false)).is_err());
        assert_eq!(progress, [50]);
    }

    #[test]
    fn checks_stock_envelopes_and_explicit_rejections() {
        let reply = |status, payload: &str| HttpReply {
            status,
            cookies: Vec::new(),
            payload: payload.as_bytes().to_vec(),
        };
        let progress = reply(
            200,
            "<RimTabletResponse><Rev>1</Rev><UpdateProgress>\
            <Status>InProgress</Status><Progress>16</Progress></UpdateProgress></RimTabletResponse>",
        );
        let result = parse_update(&progress, "UpdateProgress")
            .unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.status, "InProgress");
        assert_eq!(result.progress, Some(16));
        let denied = reply(
            400,
            "<RimTabletResponse><UpdateSend><Status>Error</Status>\
            </UpdateSend></RimTabletResponse>",
        );
        assert!(matches!(parse_update(&denied, "UpdateSend"), Err(error) if error.rejected));
        assert!(matches!(parse_update(&progress, "UpdateEnd"), Err(error) if !error.rejected));
        assert!(xml_document(b"<!DOCTYPE x><x/>").is_err());
    }

    fn tls10_fixture() -> (SslContext, String) {
        let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
        let mut name = X509NameBuilder::new().unwrap();
        name.append_entry_by_text("CN", "BB10 loopback fixture")
            .unwrap();
        let name = name.build();
        let mut certificate = X509::builder().unwrap();
        certificate.set_version(2).unwrap();
        let serial = BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap();
        certificate.set_serial_number(&serial).unwrap();
        certificate.set_subject_name(&name).unwrap();
        certificate.set_issuer_name(&name).unwrap();
        certificate.set_pubkey(&key).unwrap();
        certificate
            .set_not_before(&Asn1Time::days_from_now(0).unwrap())
            .unwrap();
        certificate
            .set_not_after(&Asn1Time::days_from_now(1).unwrap())
            .unwrap();
        certificate.sign(&key, MessageDigest::sha256()).unwrap();
        let certificate = certificate.build();
        let pin = hex(&certificate.digest(MessageDigest::sha256()).unwrap(), false);
        let mut context = SslContextBuilder::new(SslMethod::tls_server()).unwrap();
        context
            .set_min_proto_version(Some(SslVersion::TLS1))
            .unwrap();
        context
            .set_max_proto_version(Some(SslVersion::TLS1))
            .unwrap();
        context.set_cipher_list("AES128-SHA:@SECLEVEL=0").unwrap();
        context.set_certificate(&certificate).unwrap();
        context.set_private_key(&key).unwrap();
        (context.build(), pin)
    }

    fn accept_tls10(listener: &TcpListener, context: &SslContext) -> SslStream<TcpStream> {
        let (tcp, _) = listener.accept().unwrap();
        let timeout = Some(Duration::from_secs(5));
        tcp.set_read_timeout(timeout).unwrap();
        tcp.set_write_timeout(timeout).unwrap();
        let stream = Ssl::new(context).unwrap().accept(tcp).unwrap();
        assert_eq!(stream.ssl().version_str(), "TLSv1");
        stream
    }

    #[test]
    fn installs_exact_bytes_over_pinned_tls10() {
        install_fixture(true, true, false);
    }

    #[test]
    fn installs_without_password_with_close_delimited_tls_replies() {
        install_fixture(false, true, false);
    }

    #[test]
    fn skips_all_up_to_date_packages_without_starting_an_update() {
        install_fixture(false, false, false);
    }

    #[test]
    fn force_reinstall_uploads_matching_versions_but_preserves_newer_versions() {
        install_fixture(false, true, true);
    }

    fn install_fixture(password_required: bool, has_update: bool, force: bool) {
        const BAR_BYTES: &[u8] = b"fixture BAR bytes";
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (context, pin) = tls10_fixture();
        let mut handset = Handset {
            address: Ipv4Addr::LOCALHOST,
            model: "fixture".into(),
            version: "10.3.3".into(),
            fingerprint: pin,
            protocol: 3,
            tls_port: listener.local_addr().unwrap().port(),
        };
        let server = thread::spawn(move || {
            // A certificate mismatch must close the connection before any HTTP data.
            let mut denied = accept_tls10(&listener, &context);
            assert!(!matches!(denied.read(&mut [0_u8]), Ok(1)));
            let proof = challenge_response(b"demo", &[0x12, 0x34], b"xyz", 2);
            let login = format!("GET /cgi-bin/login.cgi?challenge_data={proof}&request_version=3");
            let start = format!("mode=bar&size={}", BAR_BYTES.len());
            let mut exchanges = vec![
                (
                    "GET /cgi-bin/login.cgi?request_version=3",
                    "",
                    b"".as_slice(),
                    "<AuthChallenge><Salt>1234</Salt><Challenge>xyz</Challenge><ICount>2</ICount></AuthChallenge>",
                    "Set-Cookie: session=challenge; Secure\r\n",
                ),
                (
                    login.as_str(),
                    "session=challenge",
                    b"",
                    "<Auth><Status>Success</Status></Auth>",
                    "Set-Cookie: session=authorized; Secure\r\n",
                ),
                (
                    "POST /cgi-bin/dynamicProperties.cgi",
                    "session=authorized",
                    b"Get%20Dynamic%20Properties=Get%20Dynamic%20Properties",
                    "<DynamicProperties><DeviceSoftware>\
                        <Application><PackageId>same</PackageId><PackageVersion>1.0.0.0</PackageVersion></Application>\
                        <Application><PackageId>newer</PackageId><PackageVersion>1.10</PackageVersion></Application>\
                        <Application><PackageId>fixture</PackageId><PackageVersion>1.9</PackageVersion></Application>\
                    </DeviceSoftware></DynamicProperties>",
                    "",
                ),
                (
                    "POST /cgi-bin/update.cgi",
                    "session=authorized",
                    start.as_bytes(),
                    "<UpdateStart/>",
                    "",
                ),
                (
                    "POST /cgi-bin/update.cgi?type=bar",
                    "session=authorized",
                    BAR_BYTES,
                    "<UpdateSend/>",
                    "",
                ),
                (
                    "POST /cgi-bin/update.cgi",
                    "session=authorized",
                    b"",
                    "<UpdateProgress><Status>InProgress</Status><Progress>55</Progress></UpdateProgress>",
                    "",
                ),
                (
                    "POST /cgi-bin/update.cgi",
                    "session=authorized",
                    b"",
                    "<UpdateProgress><Status>Success</Status></UpdateProgress>",
                    "",
                ),
                (
                    "POST /cgi-bin/update.cgi",
                    "session=authorized",
                    b"status=success",
                    "<UpdateEnd/>",
                    "",
                ),
            ];
            if !has_update {
                exchanges.truncate(3);
            }
            if !password_required {
                exchanges[0].3 = exchanges[1].3;
                exchanges[0].4 = exchanges[1].4;
                exchanges.remove(1);
            }
            for (endpoint, cookie, body, reply, set_cookie) in exchanges {
                let stream = accept_tls10(&listener, &context);
                let mut stream = BufReader::new(stream);
                let mut request = String::new();
                stream.read_line(&mut request).unwrap();
                assert_eq!(request, format!("{endpoint} HTTP/1.1\r\n"));
                let mut length = 0;
                let mut observed_cookie = String::new();
                loop {
                    let mut line = String::new();
                    assert_ne!(stream.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("Cookie: ") {
                        observed_cookie = value.trim().into();
                    }
                    if let Some(value) = line.strip_prefix("Content-Length: ") {
                        length = value.trim().parse().unwrap();
                    }
                }
                assert_eq!(observed_cookie, cookie);
                assert_eq!(length, body.len());
                let mut received = vec![0; length];
                stream.read_exact(&mut received).unwrap();
                assert_eq!(received, body);
                let payload = format!("<RimTabletResponse><Rev>1</Rev>{reply}</RimTabletResponse>");
                let framing = if password_required {
                    format!("Content-Length: {}\r\n", payload.len())
                } else {
                    "Connection: close\r\n".into()
                };
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 200 OK\r\n{framing}{set_cookie}\r\n{payload}"
                )
                .unwrap();
            }
        });

        let approved_pin = std::mem::replace(&mut handset.fingerprint, "0".repeat(64));
        let mut wrong =
            Device::new(handset.clone()).unwrap_or_else(|error| panic!("{}", error.message));
        assert!(
            matches!(wrong.authenticate(|| panic!("Certificate mismatch must not request a password")), Err(error) if error.message == "Handset certificate changed")
        );
        handset.fingerprint = approved_pin;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.bar");
        std::fs::write(&path, BAR_BYTES).unwrap();
        let package = Package {
            path,
            package_id: "fixture".into(),
            name: "Fixture".into(),
            version: "1.10".into(),
            size: BAR_BYTES.len() as u64,
            sha256: sha256(BAR_BYTES),
            patch_carrier: false,
        };
        let mut events = Vec::new();
        let same_version = Package {
            package_id: "same".into(),
            version: "1".into(),
            path: if force {
                package.path.clone()
            } else {
                directory.path().join("must-not-stage-same.bar")
            },
            ..package.clone()
        };
        let newer_version = Package {
            package_id: "newer".into(),
            version: "1.9".into(),
            path: directory.path().join("must-not-stage-newer.bar"),
            ..package.clone()
        };
        let ask_password = || {
            assert!(password_required, "Password-free handset must not prompt");
            Some("demo".into())
        };
        let mut selected = vec![same_version, newer_version];
        if has_update && !force {
            selected.push(package);
        }
        install(handset, ask_password, &selected, force, |index, message| {
            events.push((index, message))
        })
        .unwrap();
        assert_eq!(
            events.contains(&(Some(0), "Already installed".into())),
            !force
        );
        assert!(events.contains(&(Some(1), "Newer version installed".into())));
        let uploaded_index = Some(if force { 0 } else { 2 });
        assert_eq!(
            events.contains(&(uploaded_index, InstallEvent::Uploading(100))),
            has_update
        );
        assert_eq!(
            events.contains(&(uploaded_index, InstallEvent::Installing(55))),
            has_update
        );
        assert_eq!(
            events.contains(&(uploaded_index, "Installed".into())),
            has_update
        );
        assert_eq!(
            events.last(),
            Some(&(
                None,
                InstallEvent::Message(format!(
                    "Installed {} · Skipped {}",
                    usize::from(has_update),
                    if force { 1 } else { 2 }
                ))
            ))
        );
        server.join().unwrap();
    }
}
