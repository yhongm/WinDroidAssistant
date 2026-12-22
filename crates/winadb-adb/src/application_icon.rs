//! Best-effort launcher icon extraction from an installed APK.
//!
//! Android has no dedicated "give me this app icon" ADB command. The bytes
//! live inside the APK ZIP: compiled `AndroidManifest.xml` names a resource
//! id, `resources.arsc` maps that id to a file, and the image itself sits
//! under `res/`. This module therefore reads only the ZIP tail, the central
//! directory, and the few entries it actually needs — not the whole APK.
//!
//! Any device or parse failure that means "no usable icon" becomes
//! `Ok(None)` so the caller can keep a generated fallback tile.

use std::{ffi::OsString, io::Read, path::Path, time::Duration};

use winadb_domain::{ApplicationIconData, BridgeError, DeviceSerial, PackageName};

use crate::process::run_bounded;

/// Icons are shown in a compact grid; anything larger is wasted upload.
const GRID_EDGE: u32 = 96;
const STDERR_CAP: usize = 8 * 1024;
const TAIL_WINDOW: u64 = 192 * 1024;
const MAX_DIRECTORY: u64 = 16 * 1024 * 1024;
const MAX_ENTRY: u64 = 12 * 1024 * 1024;
const LOCAL_HEADER: u64 = 30;
const EOCD_MIN: usize = 22;
const MAX_ZIP_COMMENT: usize = 65_535;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_LOCAL: u32 = 0x0403_4b50;
const ZIP_STORED: u16 = 0;
const ZIP_DEFLATE: u16 = 8;
const ZIP64_MARK: u32 = u32::MAX;
const CHUNK_STRING_POOL: u16 = 0x0001;
const CHUNK_XML: u16 = 0x0003;
const CHUNK_XML_START: u16 = 0x0102;
const CHUNK_TABLE: u16 = 0x0002;
const CHUNK_PACKAGE: u16 = 0x0200;
const CHUNK_TYPE: u16 = 0x0201;
const POOL_UTF8: u32 = 1 << 8;
const TYPE_REFERENCE: u8 = 0x01;
const TYPE_STRING: u8 = 0x03;
const TYPE_COLOR_MIN: u8 = 0x1c;
const TYPE_COLOR_MAX: u8 = 0x1f;
const ENTRY_COMPLEX: u16 = 0x0001;
const TYPE_SPARSE: u8 = 0x01;
const NO_ENTRY: u32 = u32::MAX;
const FRAMEWORK_APK: &str = "/system/framework/framework-res.apk";
const ALIAS_DEPTH: u8 = 8;

// --------------------------------------------------------------------- bytes

/// Little-endian view used by every ZIP and Android resource parser here.
struct Cursor<'a> {
    bytes: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn slice(&self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.bytes.get(at..at.checked_add(len)?)
    }

    fn u8(&self, at: usize) -> Option<u8> {
        self.bytes.get(at).copied()
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let raw = self.slice(at, 2)?;
        Some(u16::from_le_bytes([raw[0], raw[1]]))
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let raw = self.slice(at, 4)?;
        Some(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }
}

fn as_usize(value: u32) -> Option<usize> {
    usize::try_from(value).ok()
}

fn as_u64(value: usize) -> Option<u64> {
    u64::try_from(value).ok()
}

// --------------------------------------------------------------------- ZIP

#[derive(Clone, Debug, Eq, PartialEq)]
struct ZipMember {
    name: String,
    method: u16,
    packed_size: u64,
    local_offset: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct EndRecord {
    directory_offset: u64,
    directory_size: u64,
    member_count: u16,
}

/// Locates the ZIP end-of-central-directory record in a buffer that ends at
/// the archive's last byte. Truncated tails and ZIP64 markers are rejected.
fn locate_end_record(tail: &[u8]) -> Option<EndRecord> {
    if tail.len() < EOCD_MIN {
        return None;
    }
    let cursor = Cursor::new(tail);
    let scan_from = tail.len().saturating_sub(EOCD_MIN + MAX_ZIP_COMMENT);
    let mut at = tail.len() - EOCD_MIN;
    loop {
        if cursor.u32(at) == Some(SIG_EOCD) {
            let comment_len = usize::from(cursor.u16(at + 20)?);
            if at.checked_add(EOCD_MIN)?.checked_add(comment_len)? == tail.len() {
                let member_count = cursor.u16(at + 10)?;
                let directory_size = cursor.u32(at + 12)?;
                let directory_offset = cursor.u32(at + 16)?;
                // 已安装 APK 几乎从不使用 ZIP64；遇到哨兵值直接放弃，避免误读。
                if directory_size == ZIP64_MARK || directory_offset == ZIP64_MARK {
                    return None;
                }
                return Some(EndRecord {
                    directory_offset: u64::from(directory_offset),
                    directory_size: u64::from(directory_size),
                    member_count,
                });
            }
        }
        if at == scan_from {
            return None;
        }
        at -= 1;
    }
}

fn zip_name(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

/// Parses a complete central directory. A truncated record yields `None`
/// rather than a partial member list.
fn read_central_directory(directory: &[u8], expected: u16) -> Option<Vec<ZipMember>> {
    let cursor = Cursor::new(directory);
    let mut members = Vec::new();
    let mut at = 0usize;
    while at < directory.len() {
        if cursor.u32(at) != Some(SIG_CENTRAL) {
            return None;
        }
        let method = cursor.u16(at + 10)?;
        let packed_size = u64::from(cursor.u32(at + 20)?);
        let name_len = usize::from(cursor.u16(at + 28)?);
        let extra_len = usize::from(cursor.u16(at + 30)?);
        let comment_len = usize::from(cursor.u16(at + 32)?);
        let local_offset = u64::from(cursor.u32(at + 42)?);
        if packed_size == u64::from(ZIP64_MARK) || local_offset == u64::from(ZIP64_MARK) {
            return None;
        }
        let name_at = at.checked_add(46)?;
        let name = zip_name(cursor.slice(name_at, name_len)?);
        members.push(ZipMember {
            name,
            method,
            packed_size,
            local_offset,
        });
        at = name_at
            .checked_add(name_len)?
            .checked_add(extra_len)?
            .checked_add(comment_len)?;
        if at > directory.len() {
            return None;
        }
    }
    if expected != 0 && members.len() != usize::from(expected) {
        return None;
    }
    Some(members)
}

fn inflate_raw(packed: &[u8], unpacked_hint: usize) -> Option<Vec<u8>> {
    let mut decoder = flate2::read::DeflateDecoder::new(packed);
    let mut out = Vec::with_capacity(unpacked_hint.min(64 * 1024));
    decoder
        .by_ref()
        .take(MAX_ENTRY.saturating_add(1))
        .read_to_end(&mut out)
        .ok()?;
    if as_u64(out.len())? > MAX_ENTRY {
        return None;
    }
    Some(out)
}

/// Recovers one member's payload from a buffer that starts at its local header.
fn unpack_local_member(local: &[u8], member: &ZipMember) -> Option<Vec<u8>> {
    let cursor = Cursor::new(local);
    if cursor.u32(0) != Some(SIG_LOCAL) {
        return None;
    }
    let name_len = usize::from(cursor.u16(26)?);
    let extra_len = usize::from(cursor.u16(28)?);
    let data_at = LOCAL_HEADER
        .checked_add(as_u64(name_len)?)?
        .checked_add(as_u64(extra_len)?)?;
    let data_at = usize::try_from(data_at).ok()?;
    let packed_len = usize::try_from(member.packed_size).ok()?;
    // 本地 extra 可能比中央目录更长，缓冲不够时放弃这一项
    let packed = cursor.slice(data_at, packed_len)?;
    match member.method {
        ZIP_STORED => Some(packed.to_vec()),
        ZIP_DEFLATE => inflate_raw(packed, packed_len.saturating_mul(2)),
        _ => None,
    }
}

fn find_member<'a>(members: &'a [ZipMember], name: &str) -> Option<&'a ZipMember> {
    members.iter().find(|member| member.name == name)
}

// -------------------------------------------------------------- string pool

#[derive(Clone, Debug, Default)]
struct StringTable {
    items: Vec<String>,
}

impl StringTable {
    fn get(&self, index: u32) -> Option<&str> {
        self.items.get(as_usize(index)?).map(String::as_str)
    }
}

fn take_len8(bytes: &[u8], cursor: &mut usize) -> Option<usize> {
    let first = usize::from(*bytes.get(*cursor)?);
    *cursor = cursor.checked_add(1)?;
    if first & 0x80 == 0 {
        return Some(first);
    }
    let second = usize::from(*bytes.get(*cursor)?);
    *cursor = cursor.checked_add(1)?;
    Some(((first & 0x7f) << 8) | second)
}

fn take_len16(bytes: &[u8], cursor: &mut usize) -> Option<usize> {
    let view = Cursor::new(bytes);
    let first = usize::from(view.u16(*cursor)?);
    *cursor = cursor.checked_add(2)?;
    if first & 0x8000 == 0 {
        return Some(first);
    }
    let second = usize::from(view.u16(*cursor)?);
    *cursor = cursor.checked_add(2)?;
    Some(((first & 0x7fff) << 16) | second)
}

fn decode_utf8_pool_string(bytes: &[u8], start: usize) -> Option<String> {
    let mut cursor = start;
    let _utf16_units = take_len8(bytes, &mut cursor)?;
    let byte_len = take_len8(bytes, &mut cursor)?;
    let raw = bytes.get(cursor..cursor.checked_add(byte_len)?)?;
    Some(String::from_utf8_lossy(raw).into_owned())
}

fn decode_utf16_pool_string(bytes: &[u8], start: usize) -> Option<String> {
    let mut cursor = start;
    let units = take_len16(bytes, &mut cursor)?;
    let view = Cursor::new(bytes);
    let mut values = Vec::with_capacity(units);
    for _ in 0..units {
        values.push(view.u16(cursor)?);
        cursor = cursor.checked_add(2)?;
    }
    Some(String::from_utf16_lossy(&values))
}

fn parse_string_table(chunk: &[u8]) -> Option<StringTable> {
    let view = Cursor::new(chunk);
    if view.u16(0) != Some(CHUNK_STRING_POOL) {
        return None;
    }
    let count = view.u32(8)?;
    let flags = view.u32(16)?;
    let strings_start = as_usize(view.u32(20)?)?;
    let utf8 = flags & POOL_UTF8 != 0;
    let mut items = Vec::with_capacity(as_usize(count).unwrap_or(0));
    for index in 0..count {
        let offset_at = 28usize.checked_add(as_usize(index)?.checked_mul(4)?)?;
        let offset = as_usize(view.u32(offset_at)?)?;
        let start = strings_start.checked_add(offset)?;
        let text = if utf8 {
            decode_utf8_pool_string(chunk, start)?
        } else {
            decode_utf16_pool_string(chunk, start)?
        };
        items.push(text);
    }
    Some(StringTable { items })
}

// --------------------------------------------------------------- binary XML

#[derive(Clone, Debug)]
struct XmlAttr {
    name: String,
    data_type: u8,
    data: u32,
}

#[derive(Clone, Debug)]
struct XmlStart {
    name: String,
    attrs: Vec<XmlAttr>,
}

fn chunk_header(view: &Cursor<'_>, at: usize) -> Option<(u16, usize, usize)> {
    let kind = view.u16(at)?;
    let header_size = usize::from(view.u16(at + 2)?);
    let size = as_usize(view.u32(at + 4)?)?;
    if size < 8 || header_size < 8 || header_size > size {
        return None;
    }
    Some((kind, header_size, size))
}

fn parse_xml_start(chunk: &[u8], header_size: usize, pool: &StringTable) -> Option<XmlStart> {
    let view = Cursor::new(chunk);
    let name_index = view.u32(20)?;
    let name = pool.get(name_index)?.to_owned();
    let attr_start = usize::from(view.u16(24)?);
    let attr_size = usize::from(view.u16(26)?);
    let attr_count = usize::from(view.u16(28)?);
    if attr_size < 20 {
        return None;
    }
    let mut attrs = Vec::with_capacity(attr_count);
    for index in 0..attr_count {
        let at = header_size
            .checked_add(attr_start)?
            .checked_add(index.checked_mul(attr_size)?)?;
        let attr_name = pool.get(view.u32(at + 4)?)?.to_owned();
        let data_type = view.u8(at + 15)?;
        let data = view.u32(at + 16)?;
        attrs.push(XmlAttr {
            name: attr_name,
            data_type,
            data,
        });
    }
    Some(XmlStart { name, attrs })
}

fn parse_binary_xml(bytes: &[u8]) -> Option<Vec<XmlStart>> {
    let view = Cursor::new(bytes);
    if view.u16(0) != Some(CHUNK_XML) {
        return None;
    }
    let total = as_usize(view.u32(4)?)?.min(bytes.len());
    let mut pool = None;
    let mut starts = Vec::new();
    let mut at = usize::from(view.u16(2)?);
    while at.checked_add(8)? <= total {
        let (kind, header_size, size) = chunk_header(&view, at)?;
        let end = at.checked_add(size)?;
        if end > total {
            return None;
        }
        let chunk = bytes.get(at..end)?;
        match kind {
            CHUNK_STRING_POOL => pool = parse_string_table(chunk),
            CHUNK_XML_START => {
                let table = pool.as_ref()?;
                starts.push(parse_xml_start(chunk, header_size, table)?);
            }
            _ => {}
        }
        at = end;
    }
    Some(starts)
}

fn xml_reference(starts: &[XmlStart], element: &str, attribute: &str) -> Option<u32> {
    let start = starts.iter().find(|start| start.name == element)?;
    let attr = start.attrs.iter().find(|attr| attr.name == attribute)?;
    (attr.data_type == TYPE_REFERENCE).then_some(attr.data)
}

// -------------------------------------------------------------------- ARSC

#[derive(Clone, Debug)]
enum IconValue {
    Path(String),
    Argb(u32),
}

#[derive(Clone, Debug)]
struct TypeConfig {
    type_id: u8,
    density: u16,
    sparse: bool,
    entry_count: u32,
    entries_start: u32,
    start: usize,
    len: usize,
}

#[derive(Clone, Debug)]
struct PackageIndex {
    id: u32,
    configs: Vec<TypeConfig>,
}

#[derive(Clone, Debug)]
struct ResourceIndex {
    bytes: Vec<u8>,
    values: StringTable,
    packages: Vec<PackageIndex>,
}

fn read_type_config(table: &[u8], start: usize, len: usize) -> Option<TypeConfig> {
    let chunk = table.get(start..start.checked_add(len)?)?;
    let view = Cursor::new(chunk);
    let type_id = view.u8(8)?;
    let flags = view.u8(9)?;
    let entry_count = view.u32(12)?;
    let entries_start = view.u32(16)?;
    let header_size = usize::from(view.u16(2)?);
    // type 头固定 20 字节，后面紧跟 ResTable_config；headerSize 含这段 config。
    const TYPE_HEADER: usize = 20;
    if header_size < TYPE_HEADER + 16 {
        return None;
    }
    let config_size = as_usize(view.u32(TYPE_HEADER)?)?;
    // density 在 config 偏移 14。
    if config_size < 16 || TYPE_HEADER + config_size > header_size {
        return None;
    }
    let density = view.u16(TYPE_HEADER + 14)?;
    Some(TypeConfig {
        type_id,
        density,
        sparse: flags & TYPE_SPARSE != 0,
        entry_count,
        entries_start,
        start,
        len,
    })
}

fn parse_package_index(table: &[u8], start: usize, len: usize) -> Option<PackageIndex> {
    let chunk = table.get(start..start.checked_add(len)?)?;
    let view = Cursor::new(chunk);
    let header_size = usize::from(view.u16(2)?);
    let id = view.u32(8)?;
    let mut configs = Vec::new();
    let mut inner = header_size;
    while inner.checked_add(8)? <= chunk.len() {
        let (kind, _, size) = chunk_header(&view, inner)?;
        let end = inner.checked_add(size)?;
        if end > chunk.len() {
            return None;
        }
        if kind == CHUNK_TYPE {
            configs.push(read_type_config(table, start.checked_add(inner)?, size)?);
        }
        inner = end;
    }
    Some(PackageIndex { id, configs })
}

fn parse_resource_index(bytes: &[u8]) -> Option<ResourceIndex> {
    let view = Cursor::new(bytes);
    if view.u16(0) != Some(CHUNK_TABLE) {
        return None;
    }
    let total = as_usize(view.u32(4)?)?.min(bytes.len());
    let mut values = None;
    let mut packages = Vec::new();
    let mut at = usize::from(view.u16(2)?);
    while at.checked_add(8)? <= total {
        let (kind, _, size) = chunk_header(&view, at)?;
        let end = at.checked_add(size)?;
        if end > total {
            return None;
        }
        match kind {
            CHUNK_STRING_POOL => values = Some(parse_string_table(bytes.get(at..end)?)?),
            CHUNK_PACKAGE => packages.push(parse_package_index(bytes, at, size)?),
            _ => {}
        }
        at = end;
    }
    let values = values?;
    Some(ResourceIndex {
        bytes: bytes.get(..total)?.to_vec(),
        values,
        packages,
    })
}

fn config_bytes<'a>(index: &'a ResourceIndex, config: &TypeConfig) -> Option<&'a [u8]> {
    index
        .bytes
        .get(config.start..config.start.checked_add(config.len)?)
}

fn entry_offset(index: &ResourceIndex, config: &TypeConfig, entry: u32) -> Option<u32> {
    let chunk = config_bytes(index, config)?;
    let view = Cursor::new(chunk);
    let header_size = usize::from(view.u16(2)?);
    if config.sparse {
        for slot in 0..config.entry_count {
            let at = header_size.checked_add(as_usize(slot)?.checked_mul(4)?)?;
            if u32::from(view.u16(at)?) == entry {
                // 稀疏表把偏移按 4 字节单位存放。
                return Some(u32::from(view.u16(at + 2)?) << 2);
            }
        }
        None
    } else {
        if entry >= config.entry_count {
            return None;
        }
        let at = header_size.checked_add(as_usize(entry)?.checked_mul(4)?)?;
        view.u32(at)
    }
}

fn entry_typed_value(index: &ResourceIndex, config: &TypeConfig, offset: u32) -> Option<(u8, u32)> {
    if offset == NO_ENTRY {
        return None;
    }
    let chunk = config_bytes(index, config)?;
    let view = Cursor::new(chunk);
    let at = as_usize(config.entries_start)?.checked_add(as_usize(offset)?)?;
    let entry_size = usize::from(view.u16(at)?);
    let flags = view.u16(at + 2)?;
    if flags & ENTRY_COMPLEX != 0 {
        return None;
    }
    let value_at = at.checked_add(entry_size)?;
    Some((view.u8(value_at + 3)?, view.u32(value_at + 4)?))
}

fn path_kind(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        3
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".webp") {
        2
    } else if lower.ends_with(".xml") {
        1
    } else {
        0
    }
}

fn density_score(density: u16) -> u16 {
    match density {
        0 | 0xffff => 160,
        other => other.min(640),
    }
}

fn pick_best_value(
    index: &ResourceIndex,
    package: &PackageIndex,
    type_id: u8,
    entry: u32,
) -> Option<(u8, u32)> {
    let mut best: Option<(u8, u16, u8, u32)> = None;
    for config in &package.configs {
        if config.type_id != type_id {
            continue;
        }
        let Some(offset) = entry_offset(index, config, entry) else {
            continue;
        };
        let Some((data_type, data)) = entry_typed_value(index, config, offset) else {
            continue;
        };
        let kind = if data_type == TYPE_STRING {
            index.values.get(data).map(path_kind).unwrap_or(0)
        } else if (TYPE_COLOR_MIN..=TYPE_COLOR_MAX).contains(&data_type) {
            3
        } else if data_type == TYPE_REFERENCE {
            2
        } else {
            0
        };
        let rank = (kind, density_score(config.density), data_type, data);
        if best
            .as_ref()
            .is_none_or(|prev| (rank.0, rank.1) > (prev.0, prev.1))
        {
            best = Some(rank);
        }
    }
    best.map(|(_, _, data_type, data)| (data_type, data))
}

fn resolve_resource(index: &ResourceIndex, resource_id: u32, depth: u8) -> Option<IconValue> {
    if depth == 0 {
        return None;
    }
    let package_id = resource_id >> 24;
    let type_id = u8::try_from((resource_id >> 16) & 0xff).ok()?;
    let entry = resource_id & 0xffff;
    let package = index
        .packages
        .iter()
        .find(|package| package.id == package_id)
        .or_else(|| index.packages.first())?;
    let (data_type, data) = pick_best_value(index, package, type_id, entry)?;
    match data_type {
        TYPE_STRING => index
            .values
            .get(data)
            .map(|path| IconValue::Path(path.to_owned())),
        TYPE_REFERENCE if data != resource_id => resolve_resource(index, data, depth - 1),
        TYPE_COLOR_MIN..=TYPE_COLOR_MAX => Some(IconValue::Argb(data)),
        _ => None,
    }
}

// ------------------------------------------------------------------- raster

fn decode_raster(bytes: &[u8]) -> Option<image::RgbaImage> {
    let decoded = image::load_from_memory(bytes).ok()?;
    Some(decoded.to_rgba8())
}

fn fit_grid(image: image::RgbaImage) -> Option<ApplicationIconData> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return None;
    }
    let long_side = width.max(height);
    let fitted = if long_side <= GRID_EDGE {
        image
    } else {
        let scale = |side: u32| -> u32 {
            u32::try_from((u64::from(side) * u64::from(GRID_EDGE)).max(1) / u64::from(long_side))
                .unwrap_or(1)
                .max(1)
        };
        image::imageops::resize(
            &image,
            scale(width),
            scale(height),
            image::imageops::FilterType::Triangle,
        )
    };
    Some(ApplicationIconData {
        width: fitted.width(),
        height: fitted.height(),
        rgba: fitted.into_raw(),
    })
}

fn solid_layer(argb: u32) -> image::RgbaImage {
    image::RgbaImage::from_pixel(
        GRID_EDGE,
        GRID_EDGE,
        image::Rgba([
            ((argb >> 16) & 0xff) as u8,
            ((argb >> 8) & 0xff) as u8,
            (argb & 0xff) as u8,
            ((argb >> 24) & 0xff) as u8,
        ]),
    )
}

fn overlay_layers(
    background: Option<image::RgbaImage>,
    foreground: Option<image::RgbaImage>,
) -> Option<image::RgbaImage> {
    match (background, foreground) {
        (None, None) => None,
        (Some(only), None) | (None, Some(only)) => Some(only),
        (Some(base), Some(top)) => {
            let edge = base
                .width()
                .max(base.height())
                .max(top.width())
                .max(top.height())
                .max(1);
            let mut canvas =
                image::imageops::resize(&base, edge, edge, image::imageops::FilterType::Triangle);
            let top =
                image::imageops::resize(&top, edge, edge, image::imageops::FilterType::Triangle);
            image::imageops::overlay(&mut canvas, &top, 0, 0);
            Some(canvas)
        }
    }
}

// ------------------------------------------------------------------- device

struct DeviceLink<'a> {
    executable: &'a Path,
    serial: &'a DeviceSerial,
    timeout: Duration,
}

impl DeviceLink<'_> {
    fn adb_prefix(&self, verb: &str) -> Vec<OsString> {
        vec![
            OsString::from("-s"),
            OsString::from(self.serial.as_str()),
            OsString::from(verb),
        ]
    }

    async fn shell(&self, command: &str) -> Option<String> {
        let mut arguments = self.adb_prefix("shell");
        arguments.push(OsString::from(command));
        let output = run_bounded(
            self.executable,
            arguments,
            self.timeout,
            1024 * 1024,
            STDERR_CAP,
        )
        .await
        .ok()?;
        (output.exit_code == Some(0)).then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    async fn exec_out(&self, command: &str, limit: usize) -> Option<Vec<u8>> {
        let mut arguments = self.adb_prefix("exec-out");
        arguments.push(OsString::from(command));
        let output = run_bounded(self.executable, arguments, self.timeout, limit, STDERR_CAP)
            .await
            .ok()?;
        (output.exit_code == Some(0)).then_some(output.stdout)
    }
}

fn quoted_device_path(path: &str) -> Option<String> {
    if path.is_empty() || path.contains(['\'', '\n', '\r', '\0']) {
        return None;
    }
    Some(format!("'{path}'"))
}

fn parse_package_paths(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .filter(|path| !path.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn prefer_base_apk(paths: &[String]) -> Option<&str> {
    paths
        .iter()
        .find(|path| path.ends_with("/base.apk") || path.ends_with("base.apk"))
        .or_else(|| paths.first())
        .map(String::as_str)
}

fn parse_size_line(output: &str) -> Option<u64> {
    output
        .lines()
        .rev()
        .find_map(|line| line.split_whitespace().next()?.parse::<u64>().ok())
}

async fn installed_apk(link: &DeviceLink<'_>, package: &PackageName) -> Option<(String, u64)> {
    let listing = link.shell(&format!("pm path {}", package.as_str())).await?;
    let paths = parse_package_paths(&listing);
    let path = prefer_base_apk(&paths)?.to_owned();
    let quoted = quoted_device_path(&path)?;
    let size_out = link
        .shell(&format!(
            "stat -c %s {quoted} 2>/dev/null || wc -c < {quoted}"
        ))
        .await?;
    let size = parse_size_line(&size_out)?;
    Some((path, size))
}

async fn file_size(link: &DeviceLink<'_>, path: &str) -> Option<u64> {
    let quoted = quoted_device_path(path)?;
    let size_out = link
        .shell(&format!(
            "stat -c %s {quoted} 2>/dev/null || wc -c < {quoted}"
        ))
        .await?;
    parse_size_line(&size_out)
}

/// Byte-range read. `toybox dd` is tried first because some devices ship a
/// broken `/system/bin/dd` symlink; a 4 KiB aligned `dd` remains the fallback.
async fn read_file_range(
    link: &DeviceLink<'_>,
    path: &str,
    offset: u64,
    len: u64,
) -> Option<Vec<u8>> {
    if len == 0 {
        return Some(Vec::new());
    }
    let quoted = quoted_device_path(path)?;
    let toybox = format!(
        "toybox dd if={quoted} bs=65536 skip={offset} count={len} iflag=skip_bytes,count_bytes 2>/dev/null"
    );
    let toybox_limit = usize::try_from(len.saturating_add(4096)).unwrap_or(usize::MAX);
    if let Some(raw) = link.exec_out(&toybox, toybox_limit).await
        && u64::try_from(raw.len()).unwrap_or(0) >= len.min(64)
    {
        return Some(raw.into_iter().take(usize::try_from(len).ok()?).collect());
    }

    const BLOCK: u64 = 4096;
    let skip = offset / BLOCK;
    let head = offset % BLOCK;
    let count = (head + len).div_ceil(BLOCK);
    let legacy = format!("dd if={quoted} bs={BLOCK} skip={skip} count={count} 2>/dev/null");
    let legacy_limit =
        usize::try_from(count.saturating_mul(BLOCK).saturating_add(BLOCK)).unwrap_or(usize::MAX);
    let raw = link.exec_out(&legacy, legacy_limit).await?;
    let start = usize::try_from(head).ok()?;
    let take = usize::try_from(len).ok()?;
    Some(raw.into_iter().skip(start).take(take).collect())
}

struct OpenArchive {
    path: String,
    members: Vec<ZipMember>,
    resources: ResourceIndex,
}

async fn read_member(link: &DeviceLink<'_>, archive: &OpenArchive, name: &str) -> Option<Vec<u8>> {
    let member = find_member(&archive.members, name)?;
    if member.packed_size > MAX_ENTRY {
        return None;
    }
    // 本地 extra 字段可能长于中央目录记录，多读一段以免截断压缩数据。
    let slack = 8 * 1024u64;
    let name_len = as_u64(member.name.len()).unwrap_or(0);
    let want = LOCAL_HEADER
        .saturating_add(name_len)
        .saturating_add(slack)
        .saturating_add(member.packed_size);
    let buffer = read_file_range(link, &archive.path, member.local_offset, want).await?;
    unpack_local_member(&buffer, member)
}

async fn open_archive(link: &DeviceLink<'_>, path: &str, size: u64) -> Option<OpenArchive> {
    if size < EOCD_MIN as u64 {
        return None;
    }
    let tail_len = size.min(TAIL_WINDOW);
    let tail_start = size - tail_len;
    let tail = read_file_range(link, path, tail_start, tail_len).await?;
    let end = locate_end_record(&tail)?;
    if end.directory_size > MAX_DIRECTORY {
        return None;
    }
    let directory_end = end.directory_offset.checked_add(end.directory_size)?;
    if directory_end > size {
        return None;
    }
    let tail_end = tail_start.checked_add(as_u64(tail.len())?)?;
    let directory = if end.directory_offset >= tail_start && directory_end <= tail_end {
        let from = usize::try_from(end.directory_offset - tail_start).ok()?;
        let len = usize::try_from(end.directory_size).ok()?;
        tail.get(from..from.checked_add(len)?)?.to_vec()
    } else {
        read_file_range(link, path, end.directory_offset, end.directory_size).await?
    };
    let members = read_central_directory(&directory, end.member_count)?;
    let mut archive = OpenArchive {
        path: path.to_owned(),
        members,
        resources: ResourceIndex {
            bytes: Vec::new(),
            values: StringTable::default(),
            packages: Vec::new(),
        },
    };
    let arsc = read_member(link, &archive, "resources.arsc").await?;
    archive.resources = parse_resource_index(&arsc)?;
    Some(archive)
}

async fn raster_from_value(
    link: &DeviceLink<'_>,
    archive: &OpenArchive,
    value: &IconValue,
) -> Option<image::RgbaImage> {
    match value {
        IconValue::Argb(argb) => Some(solid_layer(*argb)),
        IconValue::Path(path) => {
            if path.to_ascii_lowercase().ends_with(".xml") {
                return None;
            }
            let bytes = read_member(link, archive, path).await?;
            decode_raster(&bytes)
        }
    }
}

async fn compose_adaptive_icon(
    link: &DeviceLink<'_>,
    archive: &OpenArchive,
    xml_path: &str,
) -> Option<image::RgbaImage> {
    let xml = read_member(link, archive, xml_path).await?;
    let starts = parse_binary_xml(&xml)?;
    let background = xml_reference(&starts, "background", "drawable")
        .and_then(|id| resolve_resource(&archive.resources, id, ALIAS_DEPTH));
    let foreground = xml_reference(&starts, "foreground", "drawable")
        .and_then(|id| resolve_resource(&archive.resources, id, ALIAS_DEPTH));
    let background = match background {
        Some(value) => raster_from_value(link, archive, &value).await,
        None => None,
    };
    let foreground = match foreground {
        Some(value) => raster_from_value(link, archive, &value).await,
        None => None,
    };
    overlay_layers(background, foreground)
}

async fn icon_from_archive(
    link: &DeviceLink<'_>,
    archive: OpenArchive,
    icon_id: u32,
) -> Option<ApplicationIconData> {
    let value = resolve_resource(&archive.resources, icon_id, ALIAS_DEPTH)?;
    let image = match value {
        IconValue::Path(path) if path.to_ascii_lowercase().ends_with(".xml") => {
            compose_adaptive_icon(link, &archive, &path).await
        }
        other => raster_from_value(link, &archive, &other).await,
    }?;
    fit_grid(image)
}

async fn extract_icon_pixels(
    link: &DeviceLink<'_>,
    package: &PackageName,
) -> Option<ApplicationIconData> {
    let (apk_path, apk_size) = installed_apk(link, package).await?;
    let archive = open_archive(link, &apk_path, apk_size).await?;
    let manifest = read_member(link, &archive, "AndroidManifest.xml").await?;
    let starts = parse_binary_xml(&manifest)?;
    let icon_id = xml_reference(&starts, "application", "icon")?;
    let app_package = archive.resources.packages.first().map(|package| package.id);
    // 清单引用 android:drawable 时，资源在 framework-res.apk，不在应用自己的表里。
    let archive = if app_package.is_some_and(|id| id == icon_id >> 24) {
        archive
    } else {
        let size = file_size(link, FRAMEWORK_APK).await?;
        open_archive(link, FRAMEWORK_APK, size).await?
    };
    icon_from_archive(link, archive, icon_id).await
}

/// Extracts the launcher icon, or `None` when this APK does not expose one
/// the parsers understand.
pub(crate) async fn extract_application_icon(
    executable: &Path,
    serial: &DeviceSerial,
    package: &PackageName,
    timeout: Duration,
) -> Result<Option<ApplicationIconData>, BridgeError> {
    let link = DeviceLink {
        executable,
        serial,
        timeout,
    };
    Ok(extract_icon_pixels(&link, package).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn put_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    struct TinyFile<'a> {
        name: &'a str,
        bytes: &'a [u8],
        deflate: bool,
    }

    fn deflate_bytes(bytes: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).expect("deflate write");
        encoder.finish().expect("deflate finish")
    }

    fn tiny_zip(files: &[TinyFile<'_>]) -> Vec<u8> {
        let mut local = Vec::new();
        let mut central = Vec::new();
        for file in files {
            let (method, payload) = if file.deflate {
                (ZIP_DEFLATE, deflate_bytes(file.bytes))
            } else {
                (ZIP_STORED, file.bytes.to_vec())
            };
            let offset = u32::try_from(local.len()).expect("fixture offset");
            put_u32(&mut local, SIG_LOCAL);
            put_u16(&mut local, 20);
            put_u16(&mut local, 0);
            put_u16(&mut local, method);
            put_u16(&mut local, 0);
            put_u16(&mut local, 0);
            put_u32(&mut local, 0);
            put_u32(&mut local, u32::try_from(payload.len()).expect("packed"));
            put_u32(&mut local, u32::try_from(file.bytes.len()).expect("plain"));
            put_u16(&mut local, u16::try_from(file.name.len()).expect("name"));
            put_u16(&mut local, 0);
            local.extend_from_slice(file.name.as_bytes());
            local.extend_from_slice(&payload);

            put_u32(&mut central, SIG_CENTRAL);
            put_u16(&mut central, 20);
            put_u16(&mut central, 20);
            put_u16(&mut central, 0);
            put_u16(&mut central, method);
            put_u16(&mut central, 0);
            put_u16(&mut central, 0);
            put_u32(&mut central, 0);
            put_u32(&mut central, u32::try_from(payload.len()).expect("packed"));
            put_u32(
                &mut central,
                u32::try_from(file.bytes.len()).expect("plain"),
            );
            put_u16(&mut central, u16::try_from(file.name.len()).expect("name"));
            put_u16(&mut central, 0);
            put_u16(&mut central, 0);
            put_u16(&mut central, 0);
            put_u16(&mut central, 0);
            put_u32(&mut central, 0);
            put_u32(&mut central, offset);
            central.extend_from_slice(file.name.as_bytes());
        }
        let directory_offset = u32::try_from(local.len()).expect("cd offset");
        let directory_size = u32::try_from(central.len()).expect("cd size");
        let mut zip = local;
        zip.extend_from_slice(&central);
        put_u32(&mut zip, SIG_EOCD);
        put_u16(&mut zip, 0);
        put_u16(&mut zip, 0);
        put_u16(&mut zip, u16::try_from(files.len()).expect("count"));
        put_u16(&mut zip, u16::try_from(files.len()).expect("count"));
        put_u32(&mut zip, directory_size);
        put_u32(&mut zip, directory_offset);
        put_u16(&mut zip, 0);
        zip
    }

    #[test]
    fn zip_fixture_exposes_eocd_and_members() {
        let manifest = b"manifest-bytes";
        let icon = b"png-bytes";
        let zip = tiny_zip(&[
            TinyFile {
                name: "AndroidManifest.xml",
                bytes: manifest,
                deflate: true,
            },
            TinyFile {
                name: "res/mipmap/ic.png",
                bytes: icon,
                deflate: false,
            },
        ]);

        let end = locate_end_record(&zip).expect("eocd");
        assert_eq!(end.member_count, 2);
        let from = usize::try_from(end.directory_offset).expect("offset");
        let to = from + usize::try_from(end.directory_size).expect("size");
        let members = read_central_directory(&zip[from..to], end.member_count).expect("directory");
        assert_eq!(members[0].name, "AndroidManifest.xml");
        assert_eq!(members[0].method, ZIP_DEFLATE);
        assert_eq!(members[1].name, "res/mipmap/ic.png");

        let first = usize::try_from(members[0].local_offset).expect("local");
        assert_eq!(
            unpack_local_member(&zip[first..], &members[0]).expect("inflate"),
            manifest
        );
        let second = usize::try_from(members[1].local_offset).expect("local");
        assert_eq!(
            unpack_local_member(&zip[second..], &members[1]).expect("store"),
            icon
        );
    }

    #[test]
    fn zip_rejects_truncated_archives() {
        let zip = tiny_zip(&[TinyFile {
            name: "a.txt",
            bytes: b"hello",
            deflate: false,
        }]);
        assert!(locate_end_record(&zip[..zip.len() - 1]).is_none());
        assert!(locate_end_record(&zip[..10]).is_none());
        assert!(locate_end_record(&[]).is_none());

        let end = locate_end_record(&zip).expect("eocd");
        let from = usize::try_from(end.directory_offset).expect("offset");
        let truncated_dir = &zip[from..from + 8];
        assert!(read_central_directory(truncated_dir, end.member_count).is_none());
        assert!(
            unpack_local_member(
                &[],
                &ZipMember {
                    name: "a.txt".into(),
                    method: ZIP_STORED,
                    packed_size: 5,
                    local_offset: 0,
                }
            )
            .is_none()
        );
    }

    fn utf16_pool(strings: &[&str]) -> Vec<u8> {
        let mut chunk = Vec::new();
        put_u16(&mut chunk, CHUNK_STRING_POOL);
        put_u16(&mut chunk, 28);
        let size_at = chunk.len();
        put_u32(&mut chunk, 0);
        put_u32(&mut chunk, u32::try_from(strings.len()).expect("count"));
        put_u32(&mut chunk, 0);
        put_u32(&mut chunk, 0);
        put_u32(
            &mut chunk,
            28 + u32::try_from(strings.len()).expect("count") * 4,
        );
        put_u32(&mut chunk, 0);
        let mut blob = Vec::new();
        let mut offsets = Vec::new();
        for text in strings {
            offsets.push(u32::try_from(blob.len()).expect("offset"));
            put_u16(
                &mut blob,
                u16::try_from(text.encode_utf16().count()).expect("len"),
            );
            for unit in text.encode_utf16() {
                put_u16(&mut blob, unit);
            }
            put_u16(&mut blob, 0);
        }
        for offset in offsets {
            put_u32(&mut chunk, offset);
        }
        chunk.extend_from_slice(&blob);
        let size = u32::try_from(chunk.len()).expect("size");
        chunk[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
        chunk
    }

    fn utf8_pool(strings: &[&str]) -> Vec<u8> {
        let mut chunk = Vec::new();
        put_u16(&mut chunk, CHUNK_STRING_POOL);
        put_u16(&mut chunk, 28);
        let size_at = chunk.len();
        put_u32(&mut chunk, 0);
        put_u32(&mut chunk, u32::try_from(strings.len()).expect("count"));
        put_u32(&mut chunk, 0);
        put_u32(&mut chunk, POOL_UTF8);
        put_u32(
            &mut chunk,
            28 + u32::try_from(strings.len()).expect("count") * 4,
        );
        put_u32(&mut chunk, 0);
        let mut blob = Vec::new();
        let mut offsets = Vec::new();
        for text in strings {
            offsets.push(u32::try_from(blob.len()).expect("offset"));
            blob.push(u8::try_from(text.chars().count()).expect("chars"));
            blob.push(u8::try_from(text.len()).expect("bytes"));
            blob.extend_from_slice(text.as_bytes());
            blob.push(0);
        }
        for offset in offsets {
            put_u32(&mut chunk, offset);
        }
        chunk.extend_from_slice(&blob);
        let size = u32::try_from(chunk.len()).expect("size");
        chunk[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
        chunk
    }

    #[test]
    fn string_tables_decode_utf16_and_utf8() {
        let utf16 = parse_string_table(&utf16_pool(&["icon", "res/a.png"])).expect("utf16");
        assert_eq!(utf16.get(0), Some("icon"));
        assert_eq!(utf16.get(1), Some("res/a.png"));
        let utf8 = parse_string_table(&utf8_pool(&["application", "icon"])).expect("utf8");
        assert_eq!(utf8.get(0), Some("application"));
        assert_eq!(utf8.get(1), Some("icon"));
    }

    fn xml_start(pool: &[&str], name: &str, attrs: &[(&str, u8, u32)]) -> Vec<u8> {
        let name_index = u32::try_from(pool.iter().position(|item| *item == name).expect("name"))
            .expect("index");
        let mut chunk = Vec::new();
        put_u16(&mut chunk, CHUNK_XML_START);
        put_u16(&mut chunk, 16);
        let size_at = chunk.len();
        put_u32(&mut chunk, 0);
        put_u32(&mut chunk, 1);
        put_u32(&mut chunk, u32::MAX);
        put_u32(&mut chunk, u32::MAX);
        put_u32(&mut chunk, name_index);
        put_u16(&mut chunk, 20);
        put_u16(&mut chunk, 20);
        put_u16(&mut chunk, u16::try_from(attrs.len()).expect("attrs"));
        put_u16(&mut chunk, 0);
        put_u16(&mut chunk, 0);
        put_u16(&mut chunk, 0);
        for (attr_name, data_type, data) in attrs {
            let index = u32::try_from(
                pool.iter()
                    .position(|item| *item == *attr_name)
                    .expect("attr"),
            )
            .expect("index");
            put_u32(&mut chunk, u32::MAX);
            put_u32(&mut chunk, index);
            put_u32(&mut chunk, u32::MAX);
            put_u16(&mut chunk, 8);
            chunk.push(0);
            chunk.push(*data_type);
            put_u32(&mut chunk, *data);
        }
        while chunk.len() % 4 != 0 {
            chunk.push(0);
        }
        let size = u32::try_from(chunk.len()).expect("size");
        chunk[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
        chunk
    }

    fn binary_xml(pool: &[&str], starts: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = Vec::new();
        put_u16(&mut out, CHUNK_XML);
        put_u16(&mut out, 8);
        put_u32(&mut out, 0);
        out.extend_from_slice(&utf16_pool(pool));
        for start in starts {
            out.extend_from_slice(&start);
        }
        let size = u32::try_from(out.len()).expect("size");
        out[4..8].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn binary_xml_reads_icon_references() {
        let pool = ["application", "icon", "foreground", "drawable"];
        let xml = binary_xml(
            &pool,
            vec![
                xml_start(
                    &pool,
                    "application",
                    &[("icon", TYPE_REFERENCE, 0x7f01_0002)],
                ),
                xml_start(
                    &pool,
                    "foreground",
                    &[("drawable", TYPE_REFERENCE, 0x7f02_0001)],
                ),
            ],
        );
        let starts = parse_binary_xml(&xml).expect("xml");
        assert_eq!(
            xml_reference(&starts, "application", "icon"),
            Some(0x7f01_0002)
        );
        assert_eq!(
            xml_reference(&starts, "foreground", "drawable"),
            Some(0x7f02_0001)
        );
        assert!(parse_binary_xml(b"nope").is_none());
        assert!(parse_binary_xml(&xml[..6]).is_none());
    }

    fn config_block(density: u16) -> Vec<u8> {
        let mut config = vec![0u8; 28];
        config[0..4].copy_from_slice(&28u32.to_le_bytes());
        config[14..16].copy_from_slice(&density.to_le_bytes());
        config
    }

    fn type_chunk(
        type_id: u8,
        density: u16,
        sparse: bool,
        entries: &[Option<(u8, u32)>],
    ) -> Vec<u8> {
        let config = config_block(density);
        let present = entries.iter().filter(|slot| slot.is_some()).count();
        let offsets = if sparse {
            present * 4
        } else {
            entries.len() * 4
        };
        let header_size = 20 + config.len();
        let entries_start = header_size + offsets;
        let mut chunk = Vec::new();
        put_u16(&mut chunk, CHUNK_TYPE);
        put_u16(&mut chunk, u16::try_from(header_size).expect("header"));
        let size_at = chunk.len();
        put_u32(&mut chunk, 0);
        chunk.push(type_id);
        chunk.push(u8::from(sparse));
        put_u16(&mut chunk, 0);
        let counted = if sparse { present } else { entries.len() };
        put_u32(&mut chunk, u32::try_from(counted).expect("entries"));
        put_u32(&mut chunk, u32::try_from(entries_start).expect("start"));
        chunk.extend_from_slice(&config);

        let mut body = Vec::new();
        let mut table = Vec::new();
        for (index, slot) in entries.iter().enumerate() {
            let Some((data_type, data)) = slot else {
                if !sparse {
                    put_u32(&mut table, NO_ENTRY);
                }
                continue;
            };
            if sparse {
                put_u16(&mut table, u16::try_from(index).expect("idx"));
                put_u16(
                    &mut table,
                    u16::try_from(body.len() / 4).expect("sparse offset"),
                );
            } else {
                put_u32(&mut table, u32::try_from(body.len()).expect("offset"));
            }
            put_u16(&mut body, 8);
            put_u16(&mut body, 0);
            put_u32(&mut body, u32::try_from(index).expect("key"));
            put_u16(&mut body, 8);
            body.push(0);
            body.push(*data_type);
            put_u32(&mut body, *data);
        }
        chunk.extend_from_slice(&table);
        chunk.extend_from_slice(&body);
        let size = u32::try_from(chunk.len()).expect("size");
        chunk[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
        chunk
    }

    fn resource_table(values: &[&str], package_id: u32, types: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        put_u16(&mut out, CHUNK_TABLE);
        put_u16(&mut out, 12);
        put_u32(&mut out, 0);
        put_u32(&mut out, 1);
        out.extend_from_slice(&utf16_pool(values));

        let mut package = Vec::new();
        put_u16(&mut package, CHUNK_PACKAGE);
        put_u16(&mut package, 288);
        let size_at = package.len();
        put_u32(&mut package, 0);
        put_u32(&mut package, package_id);
        package.extend(std::iter::repeat_n(0u8, 256));
        put_u32(&mut package, 0);
        put_u32(&mut package, 0);
        put_u32(&mut package, 0);
        put_u32(&mut package, 0);
        put_u32(&mut package, 0);
        for chunk in types {
            package.extend_from_slice(chunk);
        }
        let size = u32::try_from(package.len()).expect("size");
        package[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&package);
        let size = u32::try_from(out.len()).expect("size");
        out[4..8].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn resource_table_prefers_a_bitmap_and_follows_aliases() {
        let values = ["res/mipmap-mdpi/ic.xml", "res/mipmap/ic.png"];
        let table = resource_table(
            &values,
            0x7f,
            &[
                type_chunk(1, 160, false, &[Some((TYPE_STRING, 0))]),
                type_chunk(1, 320, false, &[Some((TYPE_STRING, 1))]),
                type_chunk(2, 320, false, &[Some((TYPE_REFERENCE, 0x7f01_0000))]),
            ],
        );
        let index = parse_resource_index(&table).expect("arsc");
        match resolve_resource(&index, 0x7f01_0000, ALIAS_DEPTH).expect("icon") {
            IconValue::Path(path) => assert_eq!(path, "res/mipmap/ic.png"),
            IconValue::Argb(_) => panic!("expected path"),
        }
        match resolve_resource(&index, 0x7f02_0000, ALIAS_DEPTH).expect("alias") {
            IconValue::Path(path) => assert_eq!(path, "res/mipmap/ic.png"),
            IconValue::Argb(_) => panic!("expected path"),
        }
        assert!(parse_resource_index(b"xxxx").is_none());
        assert!(parse_resource_index(&table[..8]).is_none());
    }

    #[test]
    fn resource_table_reads_sparse_and_color_entries() {
        let table = resource_table(
            &["res/mipmap/ic.webp"],
            0x7f,
            &[
                type_chunk(1, 480, true, &[None, Some((TYPE_STRING, 0))]),
                type_chunk(2, 0, false, &[Some((0x1c, 0xff11_2233))]),
            ],
        );
        let index = parse_resource_index(&table).expect("arsc");
        assert!(matches!(
            resolve_resource(&index, 0x7f01_0001, ALIAS_DEPTH),
            Some(IconValue::Path(path)) if path == "res/mipmap/ic.webp"
        ));
        assert!(matches!(
            resolve_resource(&index, 0x7f02_0000, ALIAS_DEPTH),
            Some(IconValue::Argb(0xff11_2233))
        ));
        assert!(resolve_resource(&index, 0x7f01_0000, ALIAS_DEPTH).is_none());
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut cursor, image::ImageFormat::Png)
            .expect("png");
        cursor.into_inner()
    }

    #[test]
    fn raster_decode_caps_the_grid_edge() {
        let decoded = decode_raster(&png_bytes(240, 120)).expect("decode");
        let icon = fit_grid(decoded).expect("fit");
        assert_eq!((icon.width, icon.height), (96, 48));
        assert_eq!(icon.rgba.len(), 96 * 48 * 4);
        let kept = fit_grid(decode_raster(&png_bytes(48, 48)).expect("small")).expect("kept");
        assert_eq!((kept.width, kept.height), (48, 48));
        assert!(decode_raster(b"not-an-image").is_none());
    }

    #[test]
    fn package_listing_prefers_base_apk() {
        let listing = "package:/data/app/x/split_config.apk\npackage:/data/app/x/base.apk\n";
        let paths = parse_package_paths(listing);
        assert_eq!(prefer_base_apk(&paths), Some("/data/app/x/base.apk"));
        assert_eq!(parse_size_line("69174389\n"), Some(69_174_389));
        assert!(quoted_device_path("/data/app/x/base.apk").is_some());
        assert!(quoted_device_path("bad'path").is_none());
    }
}
