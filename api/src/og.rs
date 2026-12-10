//! Public social images with process-local caching by the current SVG fingerprint.
use super::*;
use axum::{
    body::{Body, Bytes},
    extract::{rejection::PathRejection, Path, Query},
    http::header,
};
use catalog_policy::portal::{
    og_contribution_matches_first_solution, og_contributor_eligible, og_problem_eligible,
};
use kameo::{
    message::{Context, Message},
    Actor,
};
use resvg::{tiny_skia, usvg};
use std::{
    future::Future,
    path::Path as FsPath,
    sync::{Mutex, MutexGuard, OnceLock},
};
use tokio::{
    sync::{watch, Semaphore},
    time::Instant,
};

const MAX_ENTRIES: usize = 128;
const MAX_CACHE_BYTES: usize = 20_000_000;
const MAX_CONCURRENT_RENDERS: usize = 4;
const MAX_OG_QUERIES: usize = 8;
static OG_QUERIES: Semaphore = Semaphore::const_new(MAX_OG_QUERIES);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(4);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const UNAVAILABLE: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "og_unavailable");
const PROBLEM_MISSING: ApiError = ApiError(StatusCode::NOT_FOUND, "problem_not_found");
const CONTRIBUTOR_MISSING: ApiError = ApiError(StatusCode::NOT_FOUND, "contributor_not_found");

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum OgCacheKey {
    Problem {
        problem_id: String,
        locale: &'static str,
    },
    Contributor {
        github_id: String,
        locale: &'static str,
    },
}
#[derive(Debug)]
pub(crate) struct OgImage {
    pub(crate) png: Bytes,
    etag: String,
}
type ImageResult = Result<Arc<OgImage>>;
type Flight = watch::Receiver<Option<ImageResult>>;
type RenderKey = (OgCacheKey, [u8; 32]);
pub(crate) struct Render {
    pub(crate) key: RenderKey,
    pub(crate) build: Box<dyn FnOnce() -> ImageResult + Send>,
    pub(crate) deadline: Instant,
}
struct InvalidatePublication(String);
struct Pending {
    sender: watch::Sender<Option<ImageResult>>,
    cache_result: bool,
}
struct Cached {
    image: Arc<OgImage>,
    used: Instant,
}
#[derive(Default)]
struct RenderState {
    cache: HashMap<RenderKey, Cached>,
    pending: HashMap<RenderKey, Pending>,
    bytes: usize,
}

#[derive(Actor)]
pub(crate) struct OgRenderActor {
    state: Arc<Mutex<RenderState>>,
    semaphore: Arc<Semaphore>,
}

struct PendingRender {
    state: Arc<Mutex<RenderState>>,
    key: Option<RenderKey>,
}

// verus-boundary 05f2ba8014fc5f12b9f655a8859ed51240bd65250ae8dd46f4f17f212d47c6d8 Acquire or recover the synchronous Tokio coordinator state lock.
fn lock(state: &Mutex<RenderState>) -> MutexGuard<'_, RenderState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl PendingRender {
    // verus-boundary 16dc796c24d65ccf1ece54ebca32c6db5fab232c6152ca3c309ae056aa4c22e2 Complete the shared watch reply and synchronously consume its cache slot.
    fn finish(mut self, result: ImageResult) {
        let mut state = lock(&self.state);
        let key = self.key.take().expect("a flight completes once");
        let pending = state.pending.remove(&key).expect("flight owns its slot");
        if let Ok(image) = &result {
            if pending.cache_result {
                state.insert(key, image.clone());
            }
        }
        pending.sender.send_replace(Some(result));
    }
}

impl Drop for PendingRender {
    // verus-boundary 41de9e21a575bda5e5915122640d9f13336240b4b48c75fa5d10a29f8e70b61a Close the Tokio watch channel and release its slot on task cancellation or unwind.
    fn drop(&mut self) {
        // Dropping the sender wakes every remaining waiter. No actor message is needed,
        // including when the coordinator is cancelled before it is first polled.
        if let Some(key) = self.key.take() {
            lock(&self.state).pending.remove(&key);
        }
    }
}

impl OgRenderActor {
    // verus-boundary c5633c62055464dd842d656abdcf92b53f92da2d950a6b5bd43484fd89e845d3 Initialize the actor state and the Tokio rasterization semaphore.
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(RenderState::default())),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_RENDERS)),
        }
    }

    // verus-boundary 44b8ce619836ee3c68e705e3c897e336b470ac23da8c6a897678b613ef9b0681 Schedule the Tokio coordinator and transfer the semaphore permit to the blocking worker.
    fn start_render(
        &self,
        msg: Render,
        state: &mut RenderState,
    ) -> (Flight, tokio::task::JoinHandle<()>) {
        let (sender, receiver) = watch::channel(None);
        state.pending.insert(
            msg.key.clone(),
            Pending {
                sender,
                cache_result: true,
            },
        );
        let flight = PendingRender {
            state: self.state.clone(),
            key: Some(msg.key),
        };
        let semaphore = self.semaphore.clone();
        let task = tokio::spawn(async move {
            let result = tokio::time::timeout_at(msg.deadline, async {
                let permit = semaphore.acquire_owned().await.map_err(|_| UNAVAILABLE)?;
                tokio::task::spawn_blocking(move || {
                    // The worker owns the permit until it exits, including after a timeout.
                    let _permit = permit;
                    if Instant::now() >= msg.deadline {
                        return Err(UNAVAILABLE);
                    }
                    (msg.build)()
                })
                .await
                .map_err(|_| UNAVAILABLE)?
            })
            .await
            .unwrap_or(Err(UNAVAILABLE));
            flight.finish(result);
        });
        (receiver, task)
    }
}

impl RenderState {
    // verus-boundary 83887c89615bb88d74df47272986ee99e093aaef30c743d802f36c3910de9e82 Remove a cached image and account for its byte size.
    fn remove(&mut self, key: &RenderKey) {
        if let Some(entry) = self.cache.remove(key) {
            self.bytes -= entry.image.png.len();
        }
    }

    // verus-boundary c493a314ef5ad90685aae0f4e26c83b08d31a90fb43eb3c45a90394ee2037669 Evict least recently used images and store a completed PNG within the entry and byte limits.
    fn insert(&mut self, key: RenderKey, image: Arc<OgImage>) {
        if image.png.len() > MAX_CACHE_BYTES {
            return;
        }
        self.remove(&key);
        while self.cache.len() >= MAX_ENTRIES || self.bytes + image.png.len() > MAX_CACHE_BYTES {
            let oldest = self
                .cache
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
                .expect("cache has an eviction candidate");
            self.remove(&oldest);
        }
        self.bytes += image.png.len();
        self.cache.insert(
            key,
            Cached {
                image,
                used: Instant::now(),
            },
        );
    }
}
impl Message<Render> for OgRenderActor {
    type Reply = Result<Flight>;

    // verus-boundary 1826445f9d09d34a21e2515a5ffc47cd9fa4f4c2fb2f5bd0703ff3443f3502c5 Reuse the fingerprinted PNG or Tokio watch channel and bound scheduling under capacity and deadline.
    async fn handle(&mut self, msg: Render, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        let mut state = lock(&self.state);
        if let Some(cached) = state.cache.get_mut(&msg.key) {
            cached.used = Instant::now();
            return Ok(watch::channel(Some(Ok(cached.image.clone()))).1);
        }
        if let Some(pending) = state.pending.get(&msg.key) {
            return Ok(pending.sender.subscribe());
        }
        if state.pending.len() >= MAX_ENTRIES || Instant::now() >= msg.deadline {
            return Err(UNAVAILABLE);
        }
        Ok(self.start_render(msg, &mut state).0)
    }
}

impl Message<InvalidatePublication> for OgRenderActor {
    type Reply = ();

    // verus-boundary 734d2e944e036831b175cdf386efe35991283bbc313e677a2526181e564f3c79 Remove cached publication images and contributor aggregates that may refer to the publication.
    async fn handle(&mut self, msg: InvalidatePublication, _: &mut Context<Self, ()>) {
        let affected = |key: &RenderKey| match &key.0 {
            OgCacheKey::Problem { problem_id, .. } => problem_id == &msg.0,
            OgCacheKey::Contributor { .. } => true,
        };
        let mut state = lock(&self.state);
        state.cache.retain(|key, _| !affected(key));
        state.bytes = state
            .cache
            .values()
            .map(|entry| entry.image.png.len())
            .sum();
        for (key, pending) in &mut state.pending {
            if affected(key) {
                pending.cache_result = false;
            }
        }
    }
}

// verus-boundary ae433bcd74d78871417732461746e0c299e71c7b62438639c16a95257c7fd68c Forward the committed publication change to the process-local Kameo PNG cache.
pub(crate) async fn invalidate_publication(app: &App, problem_id: &str) {
    let _ = app
        .og
        .tell(InvalidatePublication(problem_id.to_owned()))
        .await;
}

// verus-boundary a4698ef260823201b991ead766473148f2161d3ba609a7de0d4fac81f421d561 Await the shared Tokio watch channel from the rendering actor.
pub(crate) async fn render(actor: &ActorRef<OgRenderActor>, msg: Render) -> ImageResult {
    let mut flight = actor.ask(msg).await.map_err(|error| match error {
        kameo::error::SendError::HandlerError(error) => error,
        _ => UNAVAILABLE,
    })?;
    loop {
        if let Some(result) = flight.borrow_and_update().clone() {
            return result;
        }
        flight.changed().await.map_err(|_| UNAVAILABLE)?;
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OgQuery {
    lang: Option<String>,
}

// verus-boundary f79bb4a8d63471ee58b969581d9b5f24663f843fdc5819a0414081a0823c6622 Decode the PNG filename and locale using the canonical public identifier validators.
fn parse(file: String, query: OgQuery, contributor: bool) -> Result<OgCacheKey> {
    let id = file.strip_suffix(".png").ok_or(MISSING)?;
    let locale = match query.lang.as_deref().unwrap_or("en") {
        "en" => "en",
        "zh" => "zh",
        _ => return Err(invalid("invalid_locale")),
    };
    if contributor {
        if !proofs::decimal(id) {
            return Err(invalid("invalid_contributor_id"));
        }
        Ok(OgCacheKey::Contributor {
            github_id: id.into(),
            locale,
        })
    } else {
        if !og_problem_eligible(problem_ids::valid(id), true) {
            return Err(invalid("invalid_problem_id"));
        }
        Ok(OgCacheKey::Problem {
            problem_id: id.into(),
            locale,
        })
    }
}

// verus-boundary 7893470a121e6521f837b9bae863e528e156c402f7e2d512eaa3fbbe00dc62bb Read the current public localized projection and assemble its SVG.
async fn public_svg(app: &App, key: &OgCacheKey) -> Result<(String, &'static str)> {
    match key {
        OgCacheKey::Problem { problem_id, locale } => {
            let detail = problems::og_detail(app, problem_id, locale)
                .await
                .map_err(|error| {
                    if error.0 == StatusCode::NOT_FOUND {
                        PROBLEM_MISSING
                    } else {
                        error
                    }
                })?;
            let detail = serde_json::to_value(detail).map_err(|_| UNAVAILABLE)?;
            Ok((problem_svg(&detail, locale)?, locale))
        }
        OgCacheKey::Contributor { github_id, locale } => {
            let profile = contributors::og_profile(&app.store, github_id, locale).await?;
            let profile = serde_json::to_value(profile).map_err(|_| UNAVAILABLE)?;
            Ok((contributor_svg(&profile, locale)?, locale))
        }
    }
}

// verus-boundary 0d99f76795bfd95faab881339d61862d8b6c83159a62d25d4d2e0822ce9c48a5 Convert the shared image to a conditional HTTP PNG response with public caching headers.
pub(crate) fn png_response(image: Arc<OgImage>, headers: &HeaderMap) -> Response {
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').any(|tag| {
                let tag = tag.trim();
                tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == image.etag
            })
        });
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Body::from(image.png.clone()).into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, "image/png".parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "public, max-age=60".parse().unwrap());
    headers.insert(header::ETAG, image.etag.parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    response
}

// verus-boundary b48ceade7a687b077a522a0dce5cdb9ad539bca7fff6d3f72b467337a59c4290 Use a Tokio permit to admit a public lookup without waiting and release it when the lookup finishes or times out.
async fn lookup<T>(queries: &Semaphore, read: impl Future<Output = Result<T>>) -> Result<T> {
    let _permit = queries.try_acquire().map_err(|_| UNAVAILABLE)?;
    tokio::time::timeout(LOOKUP_TIMEOUT, read)
        .await
        .map_err(|_| UNAVAILABLE)?
}

// verus-boundary d3e141cc2c6c072c14dc7e98729027944d8dc01866b31c110e419ff5e882b79f Read the public record before cache lookup, then pass the SVG hash and rasterization job to Kameo under the request deadline.
async fn respond(app: App, key: OgCacheKey, headers: HeaderMap) -> Result<Response> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    tokio::time::timeout_at(deadline, async {
        let (svg, locale) = lookup(&OG_QUERIES, public_svg(&app, &key)).await?;
        let fingerprint = ring::digest::digest(&ring::digest::SHA256, svg.as_bytes());
        let image = render(
            &app.og,
            Render {
                key: (
                    key,
                    fingerprint.as_ref().try_into().expect("SHA-256 digest"),
                ),
                build: Box::new(move || rasterize(&svg, locale)),
                deadline,
            },
        )
        .await?;
        Ok(png_response(image, &headers))
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
struct PngBody(#[allow(dead_code)] Vec<u8>);

#[utoipa::path(get, path = "/api/v1/og/problems/{file}", operation_id = "getProblemOgImage",
    params(("file" = String, Path, description = "Canonical problem ID followed by .png"),
        ("lang" = Option<String>, Query, description = "en or zh")),
    responses((status = 200, description = "1200 × 630 public share image", content_type = "image/png", body = inline(PngBody)),
        (status = 304, description = "ETag matched"), (status = 400, description = "Invalid identifier or locale"),
        (status = 404, description = "Public problem not found"), (status = 503, description = "Rendering unavailable")))]
// verus-boundary e3b59817a3ef57b7a7d11d1bc74e8d475565b0228d0bf7c2fc50915083c7caa8 Validate the problem filename and locale and send the request to the render actor.
pub(crate) async fn problem(
    State(app): State<App>,
    path: std::result::Result<Path<String>, PathRejection>,
    Query(query): Query<OgQuery>,
    headers: HeaderMap,
) -> Result<Response> {
    let Path(file) = path.map_err(|_| invalid("invalid_problem_id"))?;
    respond(app, parse(file, query, false)?, headers).await
}

#[utoipa::path(get, path = "/api/v1/og/contributors/{file}", operation_id = "getContributorOgImage",
    params(("file" = String, Path, description = "Canonical positive GitHub ID followed by .png"),
        ("lang" = Option<String>, Query, description = "en or zh")),
    responses((status = 200, description = "1200 × 630 public share image", content_type = "image/png", body = inline(PngBody)),
        (status = 304, description = "ETag matched"), (status = 400, description = "Invalid identifier or locale"),
        (status = 404, description = "No public accepted first solutions"), (status = 503, description = "Rendering unavailable")))]
// verus-boundary fd056053b6d3bbae0052e30be0620bd21b6e5675d2d9ce5bda2d7382eb64ed7c Validate the contributor filename and locale and send the request to the render actor.
pub(crate) async fn contributor(
    State(app): State<App>,
    path: std::result::Result<Path<String>, PathRejection>,
    Query(query): Query<OgQuery>,
    headers: HeaderMap,
) -> Result<Response> {
    let Path(file) = path.map_err(|_| invalid("invalid_contributor_id"))?;
    respond(app, parse(file, query, true)?, headers).await
}

static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();

// verus-boundary b956e6516c15a46a427d3a67c4e3108e5704fbadef6961e85d2b19bfc4f16932 Load only explicitly selected font files into the shared font database once.
fn fonts() -> Arc<usvg::fontdb::Database> {
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            if let Some(directory) = env::var_os("OG_FONT_DIR") {
                if let Ok(entries) = std::fs::read_dir(directory) {
                    for path in entries.flatten().map(|entry| entry.path()) {
                        if matches!(
                            path.extension().and_then(|ext| ext.to_str()),
                            Some("ttf" | "otf" | "ttc")
                        ) {
                            if let Ok(bytes) = std::fs::read(path) {
                                db.load_font_data(bytes);
                            }
                        }
                    }
                }
            } else {
                for path in [
                    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
                    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
                    "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
                    "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
                    "/usr/share/fonts/truetype/liberation2/LiberationMono-Regular.ttf",
                    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                    "/System/Library/Fonts/Supplemental/Arial.ttf",
                    "/System/Library/Fonts/Menlo.ttc",
                    "/System/Library/Fonts/Hiragino Sans GB.ttc",
                ] {
                    if FsPath::new(path).is_file() {
                        if let Ok(bytes) = std::fs::read(path) {
                            db.load_font_data(bytes);
                        }
                    }
                }
            }
            db.set_sans_serif_family(if cfg!(target_os = "macos") {
                "Arial"
            } else {
                "DejaVu Sans"
            });
            db.set_monospace_family(if cfg!(target_os = "macos") {
                "Menlo"
            } else {
                "DejaVu Sans Mono"
            });
            Arc::new(db)
        })
        .clone()
}

// verus-boundary 39afafdffd0e4b2105538b8f23b561e495f66e33ae00564542b58bca2cc7be79 Parse trusted SVG markup, rasterize at the fixed dimensions and hash the encoded PNG.
pub(crate) fn rasterize(svg: &str, locale: &str) -> ImageResult {
    let options = usvg::Options {
        fontdb: fonts(),
        languages: vec![locale.to_owned()],
        ..Default::default()
    };
    if options.fontdb.faces().next().is_none() {
        return Err(UNAVAILABLE);
    }
    let tree = usvg::Tree::from_str(svg, &options).map_err(|_| UNAVAILABLE)?;
    let mut pixmap = tiny_skia::Pixmap::new(1200, 630).ok_or(UNAVAILABLE)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    // The fixed opaque background makes the premultiplied pixels valid RGBA.
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 1200, 630);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Default);
        encoder.set_adaptive_filter(png::AdaptiveFilterType::Adaptive);
        let mut writer = encoder.write_header().map_err(|_| UNAVAILABLE)?;
        writer
            .write_image_data(pixmap.data())
            .map_err(|_| UNAVAILABLE)?;
        writer.finish().map_err(|_| UNAVAILABLE)?;
    }
    let hash = ring::digest::digest(&ring::digest::SHA256, &png);
    let etag = format!(
        "\"{}\"",
        hash.as_ref()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    Ok(Arc::new(OgImage {
        png: Bytes::from(png),
        etag,
    }))
}

// verus-boundary 1af9e6be72ad29a34dd06b987f71d7d87eca9d02dada163b13d166042688abaf Escape XML entities and discard characters forbidden in XML 1.0.
fn escape(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(' '),
            ch if ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') => {}
            ch => out.push(ch),
        }
    }
    out
}

// verus-boundary 486961a407815803ca7437a9e0a6303d01a222f48bb38325dbf1e5df56d8b316 Wrap display text into bounded lines using conservative character widths and truncate the final line.
fn lines(value: &str, width: usize, max_lines: usize) -> Vec<String> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let weight = |ch: char| if " ilI.,:;!|".contains(ch) { 1 } else { 2 };
    let mut result = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for ch in normalized.chars() {
        let size = weight(ch);
        if used + size > width {
            if result.len() + 1 == max_lines {
                while used + 2 > width {
                    if let Some(last) = line.pop() {
                        used -= weight(last);
                    }
                }
                line.push('…');
                result.push(line);
                return result;
            }
            let tail = if let Some(space) = line.rfind(' ') {
                let tail = line.split_off(space + 1);
                line.truncate(space);
                tail
            } else {
                String::new()
            };
            result.push(line);
            line = tail;
            used = line.chars().map(weight).sum();
        }
        if line.is_empty() && ch == ' ' {
            continue;
        }
        line.push(ch);
        used += size;
    }
    if !line.is_empty() || result.is_empty() {
        result.push(line);
    }
    result
}

const FRAME: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630" viewBox="0 0 1200 630">
<rect width="1200" height="630" fill="#0b0c0f"/>
<rect x="22" y="22" width="1156" height="586" fill="none" stroke="#d4a24c" stroke-width="2"/>
<path d="M46 30H1154L1170 46V584L1154 600H46L30 584V46Z" fill="none" stroke="#e7c278" stroke-opacity=".5"/>
<g transform="translate(52 44) scale(1.5)">
<path d="M9.5 1.5h13l8 8v13l-8 8h-13l-8-8v-13z" fill="#0b0c0f" stroke="#d4a24c" stroke-width="2"/>
<path d="M10.6 4.6h10.8l6 6v10.8l-6 6H10.6l-6-6V10.6z" fill="none" stroke="#e7c278" stroke-opacity=".28" stroke-width=".75"/>
<path d="M8.6 9.5v13M8.6 16H17" fill="none" stroke="#e7c278" stroke-width="2.6" stroke-linecap="square"/>
<path d="M21 12.2l3.8 3.8-3.8 3.8-3.8-3.8z" fill="#e7c278"/>
</g>
<path d="M52 104H1148M52 530H1148" stroke="#d4a24c" stroke-opacity=".5"/>
"##;

// verus-boundary e173739bb0edd10ebafa8cc5318dbf4cb05b830fc8cdf69faf52232b484aa51d Write an escaped text element using the embedded Latin, CJK and monospace family preference.
fn text(svg: &mut String, x: usize, y: usize, size: usize, color: &str, value: &str, mono: bool) {
    let family = if mono {
        "DejaVu Sans Mono, Liberation Mono, Menlo, monospace"
    } else if value
        .chars()
        .any(|ch| matches!(ch, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'))
    {
        "WenQuanYi Micro Hei, Hiragino Sans GB, Noto Sans CJK SC, DejaVu Sans, Arial, sans-serif"
    } else {
        "DejaVu Sans, Arial, Liberation Sans, Noto Sans, WenQuanYi Micro Hei, Hiragino Sans GB, sans-serif"
    };
    svg.push_str(&format!(r#"<text x="{x}" y="{y}" font-size="{size}" fill="{color}" font-family="{family}">{}</text>"#, escape(value)));
}

// verus-boundary b07a9ff4dd112d3a6a453788bd1a5c0e61da6971b3e4e08bb889dd61b7cdfbd9 Initialize the shared archival frame and engraved brand title.
fn frame() -> String {
    let mut svg = FRAME.to_owned();
    text(
        &mut svg,
        118,
        76,
        24,
        "#e7c278",
        "LEAN4HUMAN · VERIFIED TRUTH LEDGER",
        true,
    );
    svg
}

// verus-boundary 8e673f23033c95920456fbcd8b5debd6c340225e13a11cfdc767502474b03a84 Read a string from an already public serialized projection.
fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

// verus-boundary 64bfb82a49f3000518492dca8fa79ff1372b1856a157d2501ec9ebb0917d42d3 Select the original literature byline and its associated reference, or the existing source fallback.
fn literature(problem: &Value, zh: bool) -> String {
    let origin = &problem["literature"]["origin"];
    let source = string(problem, "source").trim();
    if origin.is_null() && !source.is_empty() {
        return source.into();
    }
    let index = origin["referenceIndex"].as_u64().unwrap_or(0) as usize;
    let reference = &problem["references"][index];
    let names = origin["proposers"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(if zh { "、" } else { ", " })
        })
        .unwrap_or_default();
    let mut byline = if let Some(year) = origin["year"].as_u64() {
        match (zh, names.is_empty()) {
            (true, true) => format!("{year} 年提出，提出者待考"),
            (false, true) => format!("Proposed in {year} (proposer unconfirmed)"),
            (true, false) => format!("{names} {year} 年提出"),
            (false, false) => format!("Proposed by {names} ({year})"),
        }
    } else if let Some(year) = origin["sourceYear"].as_u64() {
        match (zh, names.is_empty()) {
            (true, true) => format!("见于 {year} 年原文"),
            (false, true) => format!("Documented in the {year} source"),
            (true, false) => format!("{names} 提出，见于 {year} 年原文"),
            (false, false) => format!("{names}, documented in the {year} source"),
        }
    } else {
        names
    };
    let citation = string(reference, "citation").trim();
    let locator = string(reference, "locator").trim();
    let reference_text = [
        (!citation.is_empty() && !byline.contains(citation)).then_some(citation),
        (!locator.is_empty() && !citation.contains(locator)).then_some(locator),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    if !reference_text.is_empty() {
        if !byline.is_empty() {
            byline.push_str(" — ");
        }
        byline.push_str(&reference_text);
    }
    if byline.is_empty() {
        source.into()
    } else {
        byline
    }
}

// verus-boundary 2ec14e65b1809a0533913d4194e36700acea1e080aa4a011c55973ac81828f10 Select the status-specific localized display text and accent color.
fn verdict(status: &str, zh: bool) -> (&'static str, &'static str) {
    match (status, zh) {
        ("proved", true) => ("已证明", "#73d4aa"),
        ("proved", false) => ("Proved", "#73d4aa"),
        ("disproved", true) => ("已否证", "#80b9fa"),
        ("disproved", false) => ("Disproved", "#80b9fa"),
        (_, true) => ("待证明矿脉", "#e8b75f"),
        (_, false) => ("Open Lean 4 target", "#e8b75f"),
    }
}

// verus-boundary 0ec5210a25c09d6d6c61a88de5dc554e90da4cb7f476b32a0fd5174a365ddb4d Write a localized permanent URL and source attribution note into the shared footer.
fn footer(svg: &mut String, kind: &str, id: &str, locale: &str, note: &str) {
    let url = format!("https://lean4human.org/{locale}/{kind}/{id}");
    text(
        svg,
        52,
        554,
        if url.len() > 120 { 13 } else { 15 },
        "#d4a24c",
        &url,
        true,
    );
    text(svg, 52, 585, 18, "#bfb5a2", note, false);
    svg.push_str("</svg>");
}

// verus-boundary f2e73ccc6363d2a2986c2345ff4f3c23e5dd5aa213ab05d34ff1f531c4262e7a Render only the public problem projection into escaped SVG with first-acceptance attribution.
pub(crate) fn problem_svg(data: &Value, locale: &str) -> Result<String> {
    let id = string(data, "problemId");
    let status = string(data, "status");
    if !og_problem_eligible(problem_ids::valid(id), true)
        || !matches!(status, "proved" | "disproved" | "unproved")
    {
        return Err(PROBLEM_MISSING);
    }
    let zh = locale == "zh";
    let (label, accent) = verdict(status, zh);
    let mut svg = frame();
    let seal = id.split('-').take(4).collect::<Vec<_>>().join("-");
    text(&mut svg, 52, 136, 22, "#e7c278", &seal, true);
    svg.push_str(&format!(r##"<path d="M940 111H1136L1148 123V139L1136 151H940L928 139V123Z" fill="#15151a" stroke="{accent}" stroke-width="1.5"/><g text-anchor="middle">"##));
    text(&mut svg, 1038, 139, 21, accent, label, false);
    svg.push_str("</g>");
    for (index, line) in lines(string(data, "title"), 52, 3).iter().enumerate() {
        text(&mut svg, 52, 188 + index * 46, 40, "#f3ebda", line, false);
    }
    let origin = literature(data, zh);
    if !origin.is_empty() {
        let origin = format!(
            "{} · {origin}",
            if zh {
                "原文献出处"
            } else {
                "Original literature"
            }
        );
        for (index, line) in lines(&origin, 96, 2).iter().enumerate() {
            text(&mut svg, 52, 333 + index * 27, 22, "#bfb5a2", line, false);
        }
    }
    if status == "unproved" {
        let sha = string(&data["target"], "baselineSha");
        text(
            &mut svg,
            52,
            422,
            25,
            accent,
            if zh {
                "开放 Lean 4 形式化 · 认领解题"
            } else {
                "Open Lean 4 formalization · Claim this target"
            },
            false,
        );
        text(
            &mut svg,
            52,
            480,
            24,
            "#e7c278",
            &format!(
                "{} SHA {}",
                if zh {
                    "冻结基线"
                } else {
                    "Frozen baseline"
                },
                sha.chars().take(12).collect::<String>()
            ),
            false,
        );
    } else {
        let inscription = &data["inscription"];
        let login = string(&inscription["author"], "login").trim();
        let attribution = if login.is_empty() {
            if zh {
                "归属待确认".into()
            } else {
                "Attribution pending".into()
            }
        } else {
            format!("@{login}")
        };
        text(
            &mut svg,
            52,
            410,
            24,
            "#e7c278",
            &format!(
                "{} · {attribution}",
                if zh {
                    "本站首证归属"
                } else {
                    "Lean4Human first accepted solution"
                }
            ),
            false,
        );
        let sha = string(inscription, "proofSha");
        let contribution = &data["literature"]["contribution"];
        if og_contribution_matches_first_solution(
            contribution.is_object(),
            !sha.is_empty(),
            string(contribution, "proofSha") == sha,
        ) {
            let kind = match (string(contribution, "kind"), zh) {
                ("open-resolution", true) => "开放问题解决",
                ("open-resolution", false) => "Open resolution",
                ("formalized-proof", true) => "原证明形式化",
                ("formalized-proof", false) => "Original proof formalized",
                ("independent-proof", true) => "独立证明",
                ("independent-proof", false) => "Independent proof",
                ("special-case", true) => "特殊情形",
                ("special-case", false) => "Special case",
                _ => "",
            };
            text(&mut svg, 52, 449, 22, accent, kind, false);
        }
        let mut evidence = Vec::new();
        if !sha.is_empty() {
            evidence.push(format!("SHA {}", sha.chars().take(12).collect::<String>()));
        }
        let pr = string(inscription, "pullRequestNumber");
        if !pr.is_empty() {
            evidence.push(format!("PR #{pr}"));
        }
        let date = string(inscription, "verifiedAt");
        if let Some(date) = date.get(..10) {
            evidence.push(format!("UTC {date}"));
        }
        text(
            &mut svg,
            52,
            492,
            24,
            "#f3ebda",
            &evidence.join("   ·   "),
            true,
        );
    }
    footer(
        &mut svg,
        "problems",
        id,
        locale,
        if zh {
            "Lean4Human 记录本站首次合入，已有学术成果请引用原文献。"
        } else {
            "Lean4Human records first acceptance here. Cite the original literature for prior work."
        },
    );
    Ok(svg)
}

// verus-boundary ffc7f219e2de115e67d26737ac07affe4ff7d93c7718910b736857b91de71e53 Render a public first-solution contributor projection, using the verified positive-count eligibility policy.
pub(crate) fn contributor_svg(data: &Value, locale: &str) -> Result<String> {
    let id = string(data, "githubId");
    let summary = &data["summary"];
    let count = |field: &str| summary[field].as_u64().unwrap_or(0);
    if !og_contributor_eligible(proofs::decimal(id), count("acceptedSolutions")) {
        return Err(CONTRIBUTOR_MISSING);
    }
    let zh = locale == "zh";
    let mut svg = frame();
    text(
        &mut svg,
        52,
        185,
        46,
        "#f3ebda",
        &format!("@{}", string(data, "login")),
        false,
    );
    text(
        &mut svg,
        52,
        224,
        22,
        "#bfb5a2",
        &format!("GitHub ID {id}"),
        true,
    );
    let metrics = [
        (
            if zh {
                "采纳首解"
            } else {
                "Accepted first solutions"
            },
            count("acceptedSolutions").to_string(),
        ),
        (
            if zh {
                "开放问题解决"
            } else {
                "Open resolutions"
            },
            count("openResolutions").to_string(),
        ),
        (
            if zh {
                "原文形式化"
            } else {
                "Formalizations"
            },
            count("formalizations").to_string(),
        ),
        (
            if zh {
                "已证 / 已否证"
            } else {
                "Proved / disproved"
            },
            format!("{} / {}", count("proved"), count("disproved")),
        ),
    ];
    for (index, (label, value)) in metrics.iter().enumerate() {
        let x = 52 + index * 276;
        svg.push_str(&format!(
            r##"<rect x="{x}" y="250" width="264" height="123" fill="#15151a" stroke="#d4a24c"/>"##
        ));
        text(&mut svg, x + 12, 280, 18, "#bfb5a2", label, false);
        let size = match value.len() {
            0..=12 => 31,
            13..=30 => 13,
            _ => 9,
        };
        text(&mut svg, x + 12, 335, size, "#e7c278", value, true);
    }
    if count("uncategorized") > 0 {
        text(
            &mut svg,
            52,
            406,
            20,
            "#bfb5a2",
            &format!(
                "{} {}",
                if zh { "待归类" } else { "Unclassified" },
                count("uncategorized")
            ),
            false,
        );
    }
    if let Some(work) = data["works"].as_array().and_then(|works| works.first()) {
        let (label, accent) = verdict(string(work, "status"), zh);
        text(
            &mut svg,
            52,
            446,
            22,
            accent,
            &format!(
                "{} · {label}",
                if zh {
                    "最新代表作"
                } else {
                    "Latest accepted work"
                }
            ),
            false,
        );
        for (index, line) in lines(string(work, "title"), 92, 2).iter().enumerate() {
            text(&mut svg, 52, 475 + index * 24, 23, "#f3ebda", line, false);
        }
    }
    footer(
        &mut svg,
        "contributors",
        id,
        locale,
        if zh {
            "统计范围为 Lean4Human 采纳的首解。已有学术成果请引用原文献。"
        } else {
            "Counts cover Lean4Human first acceptances. Cite the original literature for prior work."
        },
    );
    Ok(svg)
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use tokio::sync::{mpsc, oneshot};

    #[tokio::test]
    async fn og_lookups_reject_over_capacity_and_release_on_cancellation() {
        let queries = Semaphore::new(MAX_OG_QUERIES);
        let mut in_flight = Vec::new();
        for _ in 0..MAX_OG_QUERIES {
            let mut reading = Box::pin(lookup(&queries, std::future::pending::<Result<()>>()));
            assert!(futures_util::poll!(&mut reading).is_pending());
            in_flight.push(reading);
        }
        let denied = lookup::<()>(&queries, async { panic!("over-capacity query started") }).await;
        assert_eq!(denied.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);

        drop(in_flight.pop().unwrap());
        assert!(lookup(&queries, async { Ok(()) }).await.is_ok());
        assert_eq!(queries.available_permits(), 1);
    }

    fn job(key: u8, build: impl FnOnce() -> ImageResult + Send + 'static) -> Render {
        Render {
            key: (
                OgCacheKey::Contributor {
                    github_id: "42".into(),
                    locale: "en",
                },
                [key; 32],
            ),
            deadline: Instant::now() + REQUEST_TIMEOUT,
            build: Box::new(build),
        }
    }

    #[tokio::test]
    async fn og_dropped_coordinator_closes_waiters_and_releases_key() {
        let coordinator = OgRenderActor::new();
        let mut first = job(1, || panic!("cancelled render started"));
        // Hold all permits so the coordinator cannot dispatch before cancellation.
        let permits = coordinator
            .semaphore
            .clone()
            .acquire_many_owned(4)
            .await
            .unwrap();
        let (mut flight, handle) = coordinator.start_render(first, &mut lock(&coordinator.state));
        handle.abort();
        assert!(handle.await.unwrap_err().is_cancelled());
        assert!(flight.changed().await.is_err());
        assert!(lock(&coordinator.state).pending.is_empty());
        drop(permits);

        let actor = OgRenderActor::spawn(coordinator);
        first = job(1, || {
            Ok(Arc::new(OgImage {
                png: Bytes::from_static(b"rebuilt"),
                etag: "rebuilt".into(),
            }))
        });
        assert_eq!(render(&actor, first).await.unwrap().png, "rebuilt");
        actor.stop_gracefully().await.unwrap();
        actor.wait_for_shutdown().await;
    }

    #[tokio::test]
    async fn og_fifth_worker_waits_even_when_a_running_coordinator_is_cancelled() {
        let coordinator = OgRenderActor::new();
        let (started, mut active) = mpsc::unbounded_channel();
        let mut jobs = Vec::new();
        for n in 1..=4 {
            let started = started.clone();
            let (release, blocked) = oneshot::channel();
            let (exited, worker_done) = oneshot::channel();
            let msg = job(n, move || {
                started.send(n).unwrap();
                blocked.blocking_recv().unwrap();
                exited.send(()).unwrap();
                Err(UNAVAILABLE)
            });
            let (_, handle) = coordinator.start_render(msg, &mut lock(&coordinator.state));
            jobs.push((release, worker_done, handle));
        }
        for _ in 0..4 {
            tokio::time::timeout(REQUEST_TIMEOUT, active.recv())
                .await
                .unwrap()
                .unwrap();
        }
        assert_eq!(coordinator.semaphore.available_permits(), 0);

        let (release, done, cancelled) = jobs.pop().unwrap();
        cancelled.abort();
        assert!(cancelled.await.unwrap_err().is_cancelled());
        assert_eq!(coordinator.semaphore.available_permits(), 0);

        let fifth = Render {
            deadline: Instant::now() + Duration::from_millis(100),
            ..job(5, move || {
                started.send(5).unwrap();
                panic!("fifth worker started while four permits were held");
            })
        };
        let (flight, waiting) = coordinator.start_render(fifth, &mut lock(&coordinator.state));
        waiting.await.unwrap();
        assert!(
            matches!(*flight.borrow(), Some(Err(error)) if error.0 == StatusCode::SERVICE_UNAVAILABLE)
        );
        assert!(active.try_recv().is_err());
        assert_eq!(coordinator.semaphore.available_permits(), 0);

        release.send(()).unwrap();
        done.await.unwrap();
        let recovered = job(5, || {
            Ok(Arc::new(OgImage {
                png: Bytes::from_static(b"fifth"),
                etag: "fifth".into(),
            }))
        });
        let (flight, handle) = coordinator.start_render(recovered, &mut lock(&coordinator.state));
        handle.await.unwrap();
        assert_eq!(
            flight.borrow().as_ref().unwrap().as_ref().unwrap().png,
            "fifth"
        );
        for (release, done, handle) in jobs {
            release.send(()).unwrap();
            done.await.unwrap();
            handle.await.unwrap();
        }
    }
}
