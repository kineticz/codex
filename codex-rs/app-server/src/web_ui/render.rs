use super::DashboardState;
use super::FlashMessage;
use super::FlashTone;
use super::ProviderCard;
use super::WebAuthKind;
use super::thread_browser::ThreadBrowserState;
use super::thread_browser::ThreadItemTone;
use codex_model_provider_info::WireApi;
use std::fmt::Write;

pub(super) fn render_page(dashboard: &DashboardState, flash: Option<&FlashMessage>) -> String {
    render_shell(&render_chat_home(dashboard, flash), ShellMode::Chat)
}

pub(super) fn render_settings_page(
    dashboard: &DashboardState,
    flash: Option<&FlashMessage>,
) -> String {
    let current_provider = escape_html(&dashboard.current_provider_id);
    let current_model = escape_html(
        dashboard
            .current_model
            .as_deref()
            .unwrap_or("No explicit default model"),
    );

    render_shell(
        &format!(
            r##"<main class="max-w-5xl mx-auto px-6 py-8 space-y-8 flex-1 overflow-y-auto">
  <header class="flex items-center justify-between">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight text-slate-900">Settings</h1>
      <p class="text-sm text-slate-400 mt-1">{current_provider} · {current_model}</p>
    </div>
    <a class="text-[13px] text-slate-500 hover:text-slate-800 px-3.5 py-1.5 rounded-full border border-slate-200 hover:border-slate-300 bg-white hover:bg-slate-50 transition-all" href="/">← Back to chat</a>
  </header>
  {dashboard_html}
</main>"##,
            current_provider = current_provider,
            current_model = current_model,
            dashboard_html = render_dashboard(dashboard, flash),
        ),
        ShellMode::Settings,
    )
}

pub(super) fn render_custom_provider_page(
    _dashboard: &DashboardState,
    flash: Option<&FlashMessage>,
) -> String {
    let flash_html = flash.map(render_flash).unwrap_or_default();
    render_shell(
        &format!(
            r##"<main class="max-w-3xl mx-auto px-6 py-8 space-y-8 flex-1 overflow-y-auto">
  <header class="flex items-center justify-between">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight text-slate-900">Custom Provider</h1>
      <p class="text-sm text-slate-400 mt-1">Register a provider not in the curated catalog</p>
    </div>
    <a class="text-[13px] text-slate-500 hover:text-slate-800 px-3.5 py-1.5 rounded-full border border-slate-200 hover:border-slate-300 bg-white hover:bg-slate-50 transition-all" href="/settings">← Back to settings</a>
  </header>
  {flash_html}
  {custom_panel}
</main>"##,
            flash_html = flash_html,
            custom_panel = render_custom_provider_panel(),
        ),
        ShellMode::Settings,
    )
}

pub(super) fn render_failure_page(codex_home: &str, error: &str) -> String {
    render_shell(
        &format!(
            r#"<main class="mx-auto flex min-h-screen max-w-5xl items-center px-4 py-12 sm:px-6 lg:px-8">
  <section class="card w-full border border-error/30 bg-base-100/90 shadow-2xl backdrop-blur">
    <div class="card-body gap-4">
      <p class="text-xs font-medium uppercase tracking-[0.35em] text-error">Provider Web UI</p>
      <h1 class="font-display text-4xl font-semibold text-balance">Codex web workspace could not start.</h1>
      <p class="max-w-3xl text-base text-base-content/70">The web shell is up, but the local state could not be loaded from <span class="font-mono text-sm">{}</span>.</p>
      <div class="alert alert-error shadow-sm"><span>{}</span></div>
    </div>
  </section>
</main>"#,
            escape_html(codex_home),
            escape_html(error),
        ),
        ShellMode::Settings,
    )
}

pub(super) fn render_chat_failure(error: &str) -> String {
    format!(
        r#"<main id="chat-home" class="space-y-6"><div id="provider-activity" class="htmx-indicator fixed inset-x-0 top-4 z-50 mx-auto w-fit rounded-full border border-base-300 bg-base-100/95 px-4 py-2 text-sm shadow-xl backdrop-blur"><span class="inline-flex items-center gap-2"><span class="loading loading-spinner loading-xs"></span> Updating workspace...</span></div><div class="alert alert-error shadow-xl"><div class="space-y-1"><p class="font-semibold">Chat workspace failed to refresh</p><p class="text-sm leading-6">{}</p></div></div></main>"#,
        escape_html(error),
    )
}

pub(super) fn render_failure_dashboard(error: &str) -> String {
    format!(
        r#"<div id="provider-dashboard" class="space-y-6">
  <div class="alert alert-error shadow-lg">
    <span>{}</span>
  </div>
</div>"#,
        escape_html(error),
    )
}

pub(super) fn render_thread_browser_failure(error: &str) -> String {
    format!(
        r#"<section id="thread-browser" class="space-y-4"><div class="alert alert-error shadow-lg"><span>{}</span></div></section>"#,
        escape_html(error),
    )
}

pub(super) fn render_dashboard(dashboard: &DashboardState, flash: Option<&FlashMessage>) -> String {
    let configured_count = dashboard
        .providers
        .iter()
        .filter(|provider| provider.is_configured)
        .count();
    let secret_count = dashboard
        .providers
        .iter()
        .filter(|provider| provider.has_stored_secret)
        .count();
    let current_model = escape_html(dashboard.current_model.as_deref().unwrap_or("(none)"));
    let current_provider = escape_html(&dashboard.current_provider_id);
    let config_path = escape_html(&dashboard.config_path);
    let codex_home = escape_html(&dashboard.codex_home);
    let flash_html = flash.map(render_flash).unwrap_or_default();
    let configured_cards: String = dashboard
        .providers
        .iter()
        .filter(|p| p.is_configured)
        .map(render_provider_card)
        .collect::<Vec<_>>()
        .join("");
    let unconfigured_cards: String = dashboard
        .providers
        .iter()
        .filter(|p| !p.is_configured)
        .map(render_provider_card)
        .collect::<Vec<_>>()
        .join("");

    let configured_section = if configured_cards.is_empty() {
        String::from(
            r#"<p class="text-sm text-slate-400 py-6 text-center">No providers configured yet. Connect one below or <a href="/settings/custom-provider" class="underline decoration-slate-300 hover:text-slate-600 hover:decoration-slate-400 transition-colors">add a custom provider</a>.</p>"#,
        )
    } else {
        format!(r#"<div class="grid gap-4 xl:grid-cols-2">{configured_cards}</div>"#)
    };
    let unconfigured_section = if unconfigured_cards.is_empty() {
        String::new()
    } else {
        format!(
            r##"<section class="space-y-4">
    <h2 class="text-xs font-semibold uppercase tracking-widest text-slate-400">Available</h2>
    <div class="grid gap-4 xl:grid-cols-2">{unconfigured_cards}</div>
  </section>"##
        )
    };

    let mut html = String::new();
    write!(
        html,
        r##"<div id="provider-dashboard" class="space-y-8">
  <div id="provider-activity" class="htmx-indicator fixed inset-x-0 top-4 z-50 mx-auto w-fit rounded-full border border-slate-200 bg-white/95 backdrop-blur px-4 py-2 text-sm shadow-lg">
    <span class="inline-flex items-center gap-2"><span class="loading loading-spinner loading-xs"></span> Applying change…</span>
  </div>
  {flash_html}
  <div class="flex items-center justify-between gap-4 rounded-xl border border-slate-100 bg-slate-50/60 px-5 py-3">
    <div class="flex items-center gap-x-3 text-[13px] text-slate-500">
      <span class="inline-flex items-center gap-1.5">
        <span class="inline-block h-2 w-2 rounded-full bg-emerald-400"></span>
        <span class="font-medium text-slate-700">{current_provider}</span>
      </span>
      <span class="text-slate-300">|</span>
      <span class="font-mono text-slate-500">{current_model}</span>
      <span class="text-slate-300">|</span>
      <span>{configured_count} configured · {secret_count} secrets</span>
    </div>
    <div class="flex items-center gap-3 text-[13px]">
      <a href="/settings/custom-provider" class="text-slate-500 hover:text-slate-700 transition-colors">+ Custom</a>
      <button class="text-slate-400 hover:text-slate-600 transition-colors" hx-get="/providers/dashboard" hx-target="#provider-dashboard" hx-swap="outerHTML" hx-indicator="#provider-activity">↻</button>
    </div>
  </div>
  <section class="space-y-4">
    <h2 class="text-xs font-semibold uppercase tracking-widest text-slate-400">Configured</h2>
    {configured_section}
  </section>
  {unconfigured_section}
  <p class="text-[11px] text-slate-300 font-mono pt-2">CODEX_HOME {codex_home} · {config_path}</p>
</div>"##,
        flash_html = flash_html,
        current_provider = current_provider,
        current_model = current_model,
        configured_count = configured_count,
        secret_count = secret_count,
        codex_home = codex_home,
        config_path = config_path,
        configured_section = configured_section,
        unconfigured_section = unconfigured_section,
    )
    .expect("dashboard html should render");

    html
}

pub(super) fn render_chat_home(dashboard: &DashboardState, flash: Option<&FlashMessage>) -> String {
    let flash_html = flash.map(render_flash).unwrap_or_default();
    let configured_count = dashboard
        .providers
        .iter()
        .filter(|provider| provider.is_configured)
        .count();
    let provider_notice = if configured_count == 0 {
        String::from(
            r#"<div class="alert shadow-xl"><div class="space-y-1"><p class="font-semibold">No local provider configured yet</p><p class="text-sm leading-6">Open settings from the cogwheel to connect Z.AI, DeepSeek, Anthropic, or another compatible provider.</p></div></div>"#,
        )
    } else {
        String::new()
    };

    format!(
        r##"<main id="chat-home" class="h-screen w-full flex flex-col overflow-hidden">
  <div id="provider-activity" class="htmx-indicator fixed inset-x-0 top-4 z-50 mx-auto w-fit rounded-full border border-slate-200 bg-white px-4 py-2 text-sm shadow-xl">
    <span class="inline-flex items-center gap-2"><span class="loading loading-spinner loading-xs"></span> Updating...</span>
  </div>
  {flash_html}
  {provider_notice}
  {thread_browser}
</main>"##,
        flash_html = flash_html,
        provider_notice = provider_notice,
        thread_browser = render_thread_browser(&dashboard.thread_browser),
    )
}

pub(super) fn render_thread_browser(thread_browser: &ThreadBrowserState) -> String {
    let threads_html = if thread_browser.threads.is_empty() {
        String::from(
            r#"<div class="rounded-[24px] border border-dashed border-slate-200 bg-slate-50 p-5 text-sm leading-7 text-slate-500">No persisted threads found in this Codex home yet.</div>"#,
        )
    } else {
        thread_browser
            .threads
            .iter()
            .map(|thread| {
                render_thread_summary_card(
                    thread,
                    thread_browser.selected_thread_id.as_deref() == Some(thread.id.as_str()),
                )
            })
            .collect::<Vec<_>>()
            .join("")
    };
    let detail_html = match &thread_browser.selected_thread {
        Some(thread) => render_thread_detail_card(thread),
        None => render_new_thread_panel(),
    };
    let live_update_attrs = thread_browser
        .selected_thread
        .as_ref()
        .filter(|thread| thread.is_active && thread_browser.has_live_updates)
        .map(|thread| {
            format!(
                r##" data-thread-events-url="/threads/events?thread_id={thread_id}" data-thread-refresh-url="/threads/panel?selected_thread_id={thread_id}""##,
                thread_id = escape_html(&thread.id),
            )
        })
        .unwrap_or_default();
    let poll_attrs = thread_browser
        .selected_thread
        .as_ref()
        .filter(|thread| thread.is_active && !thread_browser.has_live_updates)
        .map(|thread| {
            format!(
                r##" hx-get="/threads/panel?selected_thread_id={}" hx-trigger="every 2s" hx-target="this" hx-swap="outerHTML" hx-indicator="#provider-activity""##,
                escape_html(&thread.id),
            )
        })
        .unwrap_or_default();

    let mut html = String::new();
    write!(
        html,
      r##"<section id="thread-browser" class="flex-1 flex overflow-hidden"{poll_attrs}{live_update_attrs}>
  <aside class="w-[260px] bg-slate-50 border-r border-slate-200 flex flex-col h-full shrink-0">
    <div class="p-3 border-b border-slate-200 flex justify-between items-center gap-2">
      <button class="btn btn-sm btn-outline flex-1 rounded-full shadow-none bg-white text-slate-700" hx-get="/threads/panel?selected_thread_id=new" hx-target="#thread-browser" hx-swap="outerHTML" hx-indicator="#provider-activity">
        + New chat
      </button>
      <a class="btn btn-sm btn-ghost btn-circle" href="/settings" title="Settings">⚙</a>
    </div>
    <div class="flex-1 overflow-y-auto p-2 space-y-1">
      {threads_html}
    </div>
  </aside>
  <section class="flex-1 bg-white relative">
    <div class="absolute inset-0 max-w-3xl mx-auto w-full">
      {detail_html}
    </div>
  </section>
</section>"##,
        poll_attrs = poll_attrs,
        live_update_attrs = live_update_attrs,
        threads_html = threads_html,
        detail_html = detail_html,
    )
    .expect("thread browser html should render");
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_ui::ProviderCard;
    use crate::web_ui::ProviderEndpointCard;
    use crate::web_ui::WebAuthKind;
    use crate::web_ui::thread_browser::ThreadBrowserState;
    use crate::web_ui::thread_browser::ThreadDetailCard;

    #[test]
    fn render_thread_browser_polls_while_selected_thread_is_active() {
        let html = render_thread_browser(&ThreadBrowserState {
            threads: Vec::new(),
            selected_thread_id: Some("thread-1".to_string()),
            selected_thread: Some(ThreadDetailCard {
                id: "thread-1".to_string(),
                title: "Thread 1".to_string(),
                preview: "Preview".to_string(),
                model_provider: "mock-provider".to_string(),
                source: "CLI".to_string(),
                status: "Active".to_string(),
                is_active: true,
                cwd: "/tmp".to_string(),
                updated_at: "123".to_string(),
                turns: Vec::new(),
            }),
            has_live_updates: false,
        });

        assert!(html.contains("hx-trigger=\"every 2s\""));
        assert!(html.contains("selected_thread_id=thread-1"));
    }

    #[test]
    fn render_thread_browser_prefers_live_updates_when_available() {
        let html = render_thread_browser(&ThreadBrowserState {
            threads: Vec::new(),
            selected_thread_id: Some("thread-2".to_string()),
            selected_thread: Some(ThreadDetailCard {
                id: "thread-2".to_string(),
                title: "Thread 2".to_string(),
                preview: "Preview".to_string(),
                model_provider: "mock-provider".to_string(),
                source: "CLI".to_string(),
                status: "Active".to_string(),
                is_active: true,
                cwd: "/tmp".to_string(),
                updated_at: "123".to_string(),
                turns: Vec::new(),
            }),
            has_live_updates: true,
        });

        assert!(html.contains("data-thread-events-url=\"/threads/events?thread_id=thread-2\""));
        assert!(!html.contains("hx-trigger=\"every 2s\""));
    }

    #[test]
    fn render_page_shows_chat_home_with_settings_link() {
        let html = render_page(
            &DashboardState {
                codex_home: "/tmp/codex".to_string(),
                config_path: "/tmp/codex/config.toml".to_string(),
                current_provider_id: "deepseek".to_string(),
                current_model: Some("deepseek-chat".to_string()),
                providers: vec![ProviderCard {
                    id: "deepseek".to_string(),
                    display_name: "DeepSeek".to_string(),
                    aliases: Vec::new(),
                    auth_kind: WebAuthKind::ApiKey,
                    env_key: Some("DEEPSEEK_API_KEY".to_string()),
                    env_key_instructions: None,
                    endpoints: vec![ProviderEndpointCard {
                        wire_api: WireApi::AnthropicMessages,
                        base_url: Some("https://api.deepseek.com/anthropic".to_string()),
                        supports_websockets: false,
                    }],
                    is_curated: true,
                    is_configured: true,
                    is_current: true,
                    current_model: Some("deepseek-chat".to_string()),
                    has_stored_secret: true,
                    preferred_wire_api: WireApi::AnthropicMessages,
                    known_models: vec!["deepseek-v4-pro", "deepseek-v4-flash"],
                }],
                thread_browser: ThreadBrowserState::default(),
            },
            None,
        );

        assert!(html.contains("id=\"chat-home\""));
        assert!(html.contains("href=\"/settings\""));
        assert!(!html.contains("Provider Control Deck"));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShellMode {
    Chat,
    Settings,
}

fn render_shell(body: &str, mode: ShellMode) -> String {
    let mut html = String::from(
        r#"<!DOCTYPE html>
<html lang="en" data-theme="autumn">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <meta name="htmx-config" content='{"selfRequestsOnly":true}'>
    <title>Codex Provider Connect</title>
    <link rel="preconnect" href="https://fonts.googleapis.com">
    <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
    <link href="https://fonts.googleapis.com/css2?family=Space+Grotesk:wght@400;500;700&display=swap" rel="stylesheet">
    <link href="https://cdn.jsdelivr.net/npm/daisyui@5" rel="stylesheet" type="text/css">
    <script>
      tailwind = window.tailwind || {};
      tailwind.config = {
        theme: {
          extend: {
            fontFamily: {
              display: ['Space Grotesk', 'ui-sans-serif', 'system-ui']
            },
            boxShadow: {
              ember: '0 20px 60px rgba(120, 53, 15, 0.18)'
            }
          }
        }
      };
    </script>
    <script src="https://cdn.jsdelivr.net/npm/@tailwindcss/browser@4"></script>
    <script src="https://unpkg.com/htmx.org@2.0.4"></script>
    <script defer src="https://unpkg.com/alpinejs@3.14.9/dist/cdn.min.js"></script>
"#,
    );
    if mode == ShellMode::Chat {
        html.push_str(
            r#"    <script src="https://cdn.jsdelivr.net/npm/marked/marked.min.js"></script>
    <script src="https://cdn.jsdelivr.net/npm/dompurify@3/dist/purify.min.js"></script>
    <script>
      (() => {
        let threadEventSource = null;
        let currentThreadEventsUrl = null;
        let currentThreadRefreshUrl = null;
        let streamingMarkdownBuffer = '';
        let streamingThinkingBuffer = '';

        if (typeof marked !== 'undefined') {
          marked.setOptions({ breaks: true, gfm: true });
        }

        function closeThreadEventSource() {
          if (threadEventSource) {
            threadEventSource.close();
          }
          threadEventSource = null;
          currentThreadEventsUrl = null;
          currentThreadRefreshUrl = null;
        }

        function escapeHtml(text) {
          const d = document.createElement('div');
          d.textContent = text;
          return d.innerHTML;
        }

        function renderMarkdown(src) {
          if (typeof marked === 'undefined') return escapeHtml(src);
          const html = marked.parse(src);
          return (typeof DOMPurify !== 'undefined') ? DOMPurify.sanitize(html) : html;
        }

        function renderMarkdownMessages() {
          document.querySelectorAll('[data-markdown] pre').forEach(function(pre) {
            if (pre.dataset.rendered) return;
            pre.dataset.rendered = '1';
            const html = renderMarkdown(pre.textContent);
            const div = document.createElement('div');
            div.className = 'prose prose-sm max-w-none';
            div.innerHTML = html;
            pre.replaceWith(div);
          });
        }

        function appendThinking(text) {
          streamingThinkingBuffer += text;
          let el = document.getElementById('thinking-output');
          if (!el) {
            const chatMessages = document.getElementById('chat-messages');
            if (!chatMessages) return;
            el = document.createElement('div');
            el.id = 'thinking-output';
            el.className = 'flex justify-start w-full mb-3';
            el.innerHTML = '<div class=\"bg-slate-50 border border-slate-200 rounded-xl px-4 py-3 w-full\"><details class=\"group\" open><summary class=\"text-xs font-medium text-slate-500 cursor-pointer select-none flex items-center gap-1.5\"><span class=\"loading loading-dots loading-xs\"></span> Thinking\\u2026</summary><pre class=\"whitespace-pre-wrap break-words border-none bg-transparent m-0 p-0 font-mono text-xs text-slate-500 leading-relaxed max-h-60 overflow-y-auto mt-2\"></pre></details></div>';
            const streamEl = document.getElementById('streaming-output');
            if (streamEl) { chatMessages.insertBefore(el, streamEl); } else { chatMessages.appendChild(el); }
          }
          el.classList.remove('hidden');
          const pre = el.querySelector('pre');
          if (pre) {
            pre.textContent = streamingThinkingBuffer;
            const scrollArea = document.getElementById('chat-messages');
            if (scrollArea) scrollArea.scrollTop = scrollArea.scrollHeight;
          }
        }

        function appendDelta(text) {
          streamingMarkdownBuffer += text;
          const container = document.getElementById('streaming-output');
          if (!container) return;
          const prose = container.querySelector('.prose');
          if (prose) {
            prose.innerHTML = renderMarkdown(streamingMarkdownBuffer);
            const scrollArea = document.getElementById('chat-messages');
            if (scrollArea) scrollArea.scrollTop = scrollArea.scrollHeight;
          }
        }

        window.handlePromptSubmit = function(form) {
          const formData = new FormData(form);
          const prompt = formData.get('prompt');
          if (!prompt || !prompt.trim()) return;

          streamingMarkdownBuffer = '';
          streamingThinkingBuffer = '';

          form.querySelector('textarea[name="prompt"]').value = '';

          const chatMessages = document.getElementById('chat-messages');
          if (chatMessages) {
            const emptyState = chatMessages.querySelector('h2');
            if (emptyState && chatMessages.classList.contains('items-center')) {
              chatMessages.innerHTML = '';
              chatMessages.classList.remove('flex', 'flex-col', 'items-center', 'justify-center', 'text-center');
            }

            const userMsg = document.createElement('div');
            userMsg.className = 'flex justify-end w-full mb-3';
            userMsg.innerHTML = '<div class="bg-slate-100 rounded-3xl px-5 py-3 max-w-[85%] text-slate-900"><pre class="whitespace-pre-wrap break-words border-none bg-transparent m-0 p-0 font-sans text-base leading-relaxed">' + escapeHtml(prompt) + '</pre></div>';
            chatMessages.appendChild(userMsg);

            const thinkingEl = document.createElement('div');
            thinkingEl.id = 'thinking-output';
            thinkingEl.className = 'flex justify-start w-full mb-3 hidden';
            thinkingEl.innerHTML = '<div class="bg-slate-50 border border-slate-200 rounded-xl px-4 py-3 w-full"><details class="group" open><summary class="text-xs font-medium text-slate-500 cursor-pointer select-none flex items-center gap-1.5"><span class="loading loading-dots loading-xs"></span> Thinking\u2026</summary><pre class="whitespace-pre-wrap break-words border-none bg-transparent m-0 p-0 font-mono text-xs text-slate-500 leading-relaxed max-h-60 overflow-y-auto mt-2"></pre></details></div>';
            chatMessages.appendChild(thinkingEl);

            const streamEl = document.createElement('div');
            streamEl.id = 'streaming-output';
            streamEl.className = 'flex justify-start w-full mb-3';
            streamEl.innerHTML = '<div class="bg-transparent py-3 w-full text-slate-800"><div class="prose prose-sm max-w-none"></div></div>';
            chatMessages.appendChild(streamEl);

            chatMessages.scrollTop = chatMessages.scrollHeight;
          }

          fetch('/threads/prompt', {
            method: 'POST',
            headers: {
              'Content-Type': 'application/x-www-form-urlencoded',
              'Accept': 'application/json',
            },
            body: new URLSearchParams(formData),
          })
          .then(function(r) { return r.json(); })
          .then(function(data) {
            if (data.thread_id) {
              const tb = document.getElementById('thread-browser');
              if (tb) {
                tb.dataset.threadEventsUrl = '/threads/events?thread_id=' + encodeURIComponent(data.thread_id);
                tb.dataset.threadRefreshUrl = '/threads/panel?selected_thread_id=' + encodeURIComponent(data.thread_id);
                let hi = form.querySelector('input[name="thread_id"]');
                if (!hi) {
                  hi = document.createElement('input');
                  hi.type = 'hidden';
                  hi.name = 'thread_id';
                  form.appendChild(hi);
                }
                hi.value = data.thread_id;
                bindThreadEventSource();
              }
            }
          })
          .catch(function(err) {
            console.error('Prompt submit failed:', err);
            const el = document.getElementById('streaming-output');
            if (el) el.innerHTML = '<div class="text-red-500 text-sm py-3">Failed to send prompt. Please try again.</div>';
          });
        };

        function bindThreadEventSource() {
          const threadBrowser = document.getElementById('thread-browser');
          if (!threadBrowser) {
            closeThreadEventSource();
            return;
          }

          const threadEventsUrl = threadBrowser.dataset.threadEventsUrl;
          const threadRefreshUrl = threadBrowser.dataset.threadRefreshUrl;
          if (!threadEventsUrl || !threadRefreshUrl) {
            closeThreadEventSource();
            return;
          }

          if (
            threadEventSource &&
            currentThreadEventsUrl === threadEventsUrl &&
            currentThreadRefreshUrl === threadRefreshUrl
          ) {
            return;
          }

          closeThreadEventSource();
          currentThreadEventsUrl = threadEventsUrl;
          currentThreadRefreshUrl = threadRefreshUrl;
          threadEventSource = new EventSource(threadEventsUrl);

          const refreshThreadBrowser = () => {
            if (!document.getElementById('thread-browser')) {
              closeThreadEventSource();
              return;
            }
            console.log('[codex-web] refreshThreadBrowser GET', threadRefreshUrl);
            htmx.ajax('GET', threadRefreshUrl, {
              target: '#thread-browser',
              swap: 'outerHTML'
            });
          };

          threadEventSource.addEventListener('thread-refresh', () => {
            if (document.getElementById('streaming-output')) return;
            refreshThreadBrowser();
          });
          threadEventSource.addEventListener('thread-delta', (e) => {
            appendDelta(e.data);
          });
          threadEventSource.addEventListener('thread-thinking', (e) => {
            appendThinking(e.data);
          });
          threadEventSource.addEventListener('thread-error', (e) => {
            console.error('[codex-web] thread-error:', e.data);
            const chatMessages = document.getElementById('chat-messages');
            if (chatMessages) {
              const errEl = document.createElement('div');
              errEl.className = 'flex justify-center w-full mb-3';
              errEl.innerHTML = '<div class="bg-red-50 border border-red-200 rounded-xl px-4 py-3 w-full text-red-700 text-sm"><strong>Error:</strong> ' + escapeHtml(e.data) + '</div>';
              chatMessages.appendChild(errEl);
              chatMessages.scrollTop = chatMessages.scrollHeight;
            }
          });
          threadEventSource.addEventListener('thread-complete', () => {
            console.log('[codex-web] thread-complete received, will refresh after delay...');
            const thinkEl = document.getElementById('thinking-output');
            if (thinkEl) {
              thinkEl.removeAttribute('id');
              const loader = thinkEl.querySelector('.loading');
              if (loader) loader.remove();
              const summary = thinkEl.querySelector('summary');
              if (summary) summary.textContent = 'Thinking';
              const details = thinkEl.querySelector('details');
              if (details) details.removeAttribute('open');
            }
            streamingMarkdownBuffer = '';
            streamingThinkingBuffer = '';
            closeThreadEventSource();
            setTimeout(() => {
              console.log('[codex-web] thread-complete: refreshing now');
              refreshThreadBrowser();
            }, 500);
          });
          threadEventSource.onerror = () => {
            if (threadEventSource && threadEventSource.readyState === EventSource.CLOSED) {
              closeThreadEventSource();
            }
          };
        }

        document.addEventListener('DOMContentLoaded', () => { bindThreadEventSource(); renderMarkdownMessages(); });
        document.addEventListener('htmx:afterSwap', (evt) => {
          bindThreadEventSource(); renderMarkdownMessages();
          const cm = document.getElementById('chat-messages');
          if (cm) {
            const items = cm.querySelectorAll('[class*="mb-3"]');
            console.log('[codex-web] afterSwap: chat-messages has', items.length, 'items');
            if (items.length <= 1) {
              console.log('[codex-web] afterSwap: few items, scheduling retry in 1s');
              setTimeout(() => {
                const tb = document.getElementById('thread-browser');
                if (tb) {
                  const url = tb.dataset.threadRefreshUrl || tb.getAttribute('hx-get');
                  if (url) {
                    console.log('[codex-web] retry refresh GET', url);
                    htmx.ajax('GET', url, { target: '#thread-browser', swap: 'outerHTML' });
                  }
                }
              }, 1000);
            }
          }
        });
      })();
    </script>
"#,
        );
    }
    html.push_str(
        r#"    <style>
      [x-cloak] { display: none !important; }
      html, body { font-family: 'Space Grotesk', ui-sans-serif, system-ui, sans-serif; }
      body { background-color: #ffffff; }
      .prose pre { background: #f8fafc; border: 1px solid #e2e8f0; border-radius: 8px; padding: 12px 16px; overflow-x: auto; font-size: 13px; line-height: 1.6; }
      .prose code { background: #f1f5f9; padding: 2px 5px; border-radius: 4px; font-size: 0.875em; font-family: ui-monospace, monospace; }
      .prose pre code { background: transparent; padding: 0; border-radius: 0; font-size: inherit; }
      .prose p { margin: 0.75em 0; }
      .prose p:first-child { margin-top: 0; }
      .prose p:last-child { margin-bottom: 0; }
      .prose h1, .prose h2, .prose h3, .prose h4 { font-weight: 600; margin: 1em 0 0.5em; }
      .prose h1 { font-size: 1.5em; } .prose h2 { font-size: 1.25em; } .prose h3 { font-size: 1.1em; }
      .prose ul, .prose ol { padding-left: 1.5em; margin: 0.5em 0; }
      .prose li { margin: 0.25em 0; }
      .prose blockquote { border-left: 3px solid #cbd5e1; padding-left: 1em; color: #64748b; margin: 0.75em 0; }
      .prose table { border-collapse: collapse; width: 100%; margin: 0.75em 0; }
      .prose th, .prose td { border: 1px solid #e2e8f0; padding: 6px 12px; text-align: left; }
      .prose th { background: #f8fafc; font-weight: 600; }
      .prose hr { border: none; border-top: 1px solid #e2e8f0; margin: 1em 0; }
      .prose a { color: #2563eb; text-decoration: underline; }
    </style>
  </head>
  <body class="h-screen overflow-hidden text-slate-900 bg-white">
    <div class="h-full w-full flex flex-col">
"#,
    );
    html.push_str(body);
    html.push_str("\n    </div>\n  </body>\n</html>\n");
    html
}

fn render_custom_provider_panel() -> String {
    let input_class = "w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 placeholder:text-slate-400 focus:outline-none focus:ring-2 focus:ring-slate-300";
    let label_class = "text-[12px] font-medium text-slate-600";
    let select_class = "w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 focus:outline-none focus:ring-2 focus:ring-slate-300";
    format!(
        r##"<section class="rounded-2xl border border-slate-200 bg-white shadow-sm p-6" x-data="{{ authKind: 'api_key' }}">
  <div class="space-y-6">
    <div>
      <p class="text-xs font-semibold uppercase tracking-widest text-slate-400">Custom Endpoint</p>
      <h2 class="text-base font-semibold text-slate-900 mt-1">Bring your own provider</h2>
      <p class="text-[13px] text-slate-500 mt-1">Register a provider not in the curated catalog. Reuse an existing ID to update it.</p>
    </div>
    <form class="space-y-5" hx-post="/providers/custom/connect" hx-target="#provider-dashboard" hx-swap="outerHTML" hx-indicator="#provider-activity">
      <div class="grid gap-4 sm:grid-cols-2">
        <div class="space-y-1">
          <label class="{label_class}">Provider ID</label>
          <input class="{input_class}" type="text" name="provider_id" placeholder="zai-lab" required>
        </div>
        <div class="space-y-1">
          <label class="{label_class}">Display name</label>
          <input class="{input_class}" type="text" name="display_name" placeholder="Z.AI Lab" required>
        </div>
        <div class="space-y-1 sm:col-span-2">
          <label class="{label_class}">Base URL</label>
          <input class="{input_class}" type="url" name="base_url" placeholder="https://api.example.com/v1" required>
        </div>
        <div class="space-y-1">
          <label class="{label_class}">Wire API</label>
          <select class="{select_class}" name="wire_api">
            <option value="anthropic-messages">anthropic-messages</option>
            <option value="responses">responses</option>
            <option value="openai-chat-completions">openai-chat-completions</option>
          </select>
        </div>
        <div class="space-y-1">
          <label class="{label_class}">Default model</label>
          <input class="{input_class}" type="text" name="default_model" placeholder="glm-5.1">
        </div>
        <div class="space-y-1">
          <label class="{label_class}">Auth mode</label>
          <select class="{select_class}" name="auth_kind" x-model="authKind">
            <option value="api_key">API key</option>
            <option value="none">No auth</option>
          </select>
        </div>
        <div class="space-y-1 flex flex-col justify-end">
          <label class="{label_class}">WebSockets</label>
          <input class="toggle toggle-sm toggle-accent mt-1" type="checkbox" name="supports_websockets">
        </div>
        <div class="space-y-1" x-show="authKind === 'api_key'" x-cloak>
          <label class="{label_class}">Env key</label>
          <input class="{input_class}" type="text" name="env_key" placeholder="CUSTOM_PROVIDER_API_KEY">
        </div>
        <div class="space-y-1" x-show="authKind === 'api_key'" x-cloak>
          <label class="{label_class}">Secret</label>
          <input class="{input_class}" type="password" name="secret" placeholder="Store a local API key">
        </div>
        <div class="space-y-1 sm:col-span-2" x-show="authKind === 'api_key'" x-cloak>
          <label class="{label_class}">Env instructions</label>
          <input class="{input_class}" type="text" name="env_key_instructions" placeholder="Set CUSTOM_PROVIDER_API_KEY before launching Codex.">
        </div>
      </div>
      <label class="flex items-center gap-2.5 cursor-pointer">
        <input class="checkbox checkbox-sm checkbox-accent" type="checkbox" name="set_as_default" checked>
        <span class="text-[13px] text-slate-600">Switch to this provider immediately</span>
      </label>
      <button class="rounded-full bg-slate-800 px-5 py-1.5 text-[13px] font-medium text-white hover:bg-slate-700 transition-colors" type="submit">Save custom provider</button>
    </form>
  </div>
</section>"##,
        label_class = label_class,
        input_class = input_class,
        select_class = select_class,
    )
}

fn render_thread_summary_card(
    thread: &super::thread_browser::ThreadSummaryCard,
    is_selected: bool,
) -> String {
    let selected_classes = if is_selected {
        "bg-slate-200"
    } else {
        "hover:bg-slate-100"
    };
    format!(
        r##"<form hx-get="/threads/panel" hx-target="#thread-browser" hx-swap="outerHTML" hx-indicator="#provider-activity">
  <input type="hidden" name="selected_thread_id" value="{thread_id}">
  <button class="w-full px-2 py-1.5 text-left transition rounded-md {selected_classes}" type="submit">
    <p class="text-sm text-slate-700 truncate">{title}</p>
  </button>
</form>"##,
        thread_id = escape_html(&thread.id),
        selected_classes = selected_classes,
        title = escape_html(&thread.title),
    )
}

fn render_thread_detail_card(thread: &super::thread_browser::ThreadDetailCard) -> String {
    let turns_html = if thread.turns.is_empty() {
        String::new()
    } else {
        thread
            .turns
            .iter()
            .map(render_turn_card)
            .collect::<Vec<_>>()
            .join("")
    };

    format!(
        r#"<div class="flex flex-col h-full absolute inset-0">
  <div id="chat-messages" class="flex-1 overflow-y-auto space-y-6 px-4 pb-32">
    <div class="text-center py-4">
      <h3 class="text-2xl font-semibold text-slate-800">{title}</h3>
      <p class="text-xs text-slate-400 mt-1">started via {source}</p>
    </div>
    {turns_html}
  </div>
  <div class="absolute bottom-0 inset-x-0 bg-gradient-to-t from-white via-white to-transparent pt-6 pb-4 px-4">
    {prompt_composer}
  </div>
</div>"#,
        title = escape_html(&thread.title),
        source = escape_html(&thread.source),
        prompt_composer = render_prompt_composer(Some(thread.id.as_str())),
        turns_html = turns_html,
    )
}

fn render_new_thread_panel() -> String {
    format!(
        r#"<div class="flex flex-col h-full absolute inset-0">
  <div id="chat-messages" class="flex-1 overflow-y-auto space-y-6 px-4 pb-32 flex flex-col items-center justify-center text-center">
    <h2 class="text-3xl font-semibold text-slate-800">What can I help you with?</h2>
  </div>
  <div class="absolute bottom-0 inset-x-0 bg-gradient-to-t from-white via-white to-transparent pt-6 pb-4 px-4 w-full flex justify-center">
    <div class="w-full max-w-3xl">
      {}
    </div>
  </div>
</div>"#,
        render_prompt_composer(None),
    )
}

fn render_prompt_composer(selected_thread_id: Option<&str>) -> String {
    let hidden_thread_id = selected_thread_id
        .map(|thread_id| {
            format!(
                r#"<input type="hidden" name="thread_id" value="{}">"#,
                escape_html(thread_id),
            )
        })
        .unwrap_or_default();
    format!(
        r##"<div class="bg-slate-100 rounded-3xl p-3 border border-slate-200 focus-within:ring-2 focus-within:ring-slate-400 max-w-3xl mx-auto shadow-sm">
      <form class="flex flex-col relative" id="prompt-form" onsubmit="event.preventDefault(); handlePromptSubmit(this);">
      {hidden_thread_id}
      <textarea class="w-full bg-transparent resize-none border-none outline-none text-slate-800 placeholder:text-slate-500 min-h-[44px] max-h-48 px-2 py-1 leading-relaxed textarea-sm" name="prompt" placeholder="Message Codex..." required onkeydown="if(event.key === 'Enter' && !event.shiftKey) {{ event.preventDefault(); document.getElementById('submit-btn').click(); }}"></textarea>
      <div class="flex justify-end mt-1">
        <button id="submit-btn" class="btn btn-sm btn-circle btn-primary shadow-none" type="submit">↑</button>
      </div>
      </form>
  </div>"##,
        hidden_thread_id = hidden_thread_id,
    )
}

fn render_turn_card(turn: &super::thread_browser::TurnCard) -> String {
    let items_html = if turn.items.is_empty() {
        String::new()
    } else {
        turn.items
            .iter()
            .map(render_thread_item_card)
            .collect::<Vec<_>>()
            .join("")
    };

    format!(
        r#"<article class="space-y-4 py-2">
  {items_html}
</article>"#,
        items_html = items_html,
    )
}

fn render_thread_item_card(item: &super::thread_browser::ThreadItemCard) -> String {
    if item.tone == ThreadItemTone::Thinking {
        return format!(
            r#"<div class="flex justify-start w-full mb-3">
  <div class="bg-slate-50 border border-slate-200 rounded-xl px-4 py-3 w-full">
    <details class="group" open>
      <summary class="text-xs font-medium text-slate-500 cursor-pointer select-none flex items-center gap-1.5">Thinking</summary>
      <pre class="whitespace-pre-wrap break-words border-none bg-transparent m-0 p-0 font-mono text-xs text-slate-500 leading-relaxed max-h-60 overflow-y-auto mt-2">{body}</pre>
    </details>
  </div>
</div>"#,
            body = escape_html(&item.body),
        );
    }

    let (container_align, inline_style) = match item.tone {
        ThreadItemTone::User => (
            "flex justify-end",
            "bg-slate-100 rounded-3xl px-5 py-3 max-w-[85%] text-slate-900",
        ),
        ThreadItemTone::Assistant => (
            "flex justify-start",
            "bg-transparent py-3 w-full text-slate-800",
        ),
        ThreadItemTone::Tool => (
            "flex justify-start",
            "bg-slate-50 border border-slate-200 rounded-xl px-4 py-2 w-full font-mono text-xs text-slate-600",
        ),
        ThreadItemTone::System => (
            "flex justify-center",
            "bg-transparent py-1 w-full text-slate-500 text-xs italic",
        ),
        ThreadItemTone::Thinking => unreachable!(),
    };
    let data_markdown = match item.tone {
        ThreadItemTone::Assistant => " data-markdown",
        _ => "",
    };
    format!(
        r#"<div class="{container_align} w-full mb-3">
  <div class="{inline_style}"{data_markdown}>
    <pre class="whitespace-pre-wrap break-words border-none bg-transparent m-0 p-0 font-sans text-base leading-relaxed">{body}</pre>
  </div>
</div>"#,
        container_align = container_align,
        inline_style = inline_style,
        data_markdown = data_markdown,
        body = escape_html(&item.body),
    )
}

fn render_provider_card(card: &ProviderCard) -> String {
    let mut html = String::new();
    let title = escape_html(&card.display_name);
    let provider_id = escape_html(&card.id);
    let aliases = if card.aliases.is_empty() {
        String::new()
    } else {
        format!(
            r#"<p class="text-[11px] text-slate-400 mt-0.5">{}</p>"#,
            card.aliases
                .iter()
                .map(|alias| escape_html(alias))
                .collect::<Vec<_>>()
                .join(" · "),
        )
    };
    let env_hint = card.env_key.as_ref().map(|env_key| {
        let instructions = card
            .env_key_instructions
            .as_deref()
            .unwrap_or("Set the provider API key in your environment.");
        format!(
            r#"<div class="rounded-lg bg-slate-50 px-4 py-3 text-[13px] text-slate-500 leading-relaxed"><code class="text-[12px] font-semibold text-slate-600">{}</code><span class="text-slate-300 mx-1.5">—</span>{}</div>"#,
            escape_html(env_key),
            escape_html(instructions),
        )
    }).unwrap_or_default();
    let endpoints = card
        .endpoints
        .iter()
        .map(|endpoint| {
            render_endpoint_badge(
                endpoint.wire_api,
                endpoint.base_url.as_deref(),
                endpoint.supports_websockets,
            )
        })
        .collect::<Vec<_>>()
        .join("");
    let badges = render_status_badges(card);
    let connect_form = if card.is_curated {
        render_curated_connect_form(card)
    } else {
        render_custom_provider_note(card)
    };
    let quick_actions = if card.is_configured {
        render_quick_actions(card)
    } else {
        String::new()
    };

    write!(
        html,
        r#"<article class="rounded-2xl border border-slate-200 bg-white shadow-sm p-6 space-y-4">
  <div class="flex items-start justify-between gap-4">
    <div class="min-w-0">
      <h3 class="text-base font-semibold text-slate-900 leading-tight">{title}</h3>
      <p class="font-mono text-[11px] text-slate-400 mt-0.5">{provider_id}</p>
      {aliases}
    </div>
    <div class="flex flex-wrap gap-1.5 shrink-0">{badges}</div>
  </div>
  <div class="flex flex-wrap items-center gap-x-4 gap-y-1 text-[13px] text-slate-500">
    <span>{auth_label}</span>
  </div>
  {env_hint}
  <div class="flex flex-wrap gap-1.5">{endpoints}</div>
  {connect_form}
  {quick_actions}
</article>"#,
        title = title,
        provider_id = provider_id,
        aliases = aliases,
        badges = badges,
        auth_label = escape_html(auth_kind_label(card.auth_kind)),
        env_hint = env_hint,
        endpoints = endpoints,
        connect_form = connect_form,
        quick_actions = quick_actions,
    )
    .expect("provider card should render");

    html
}

fn render_curated_connect_form(card: &ProviderCard) -> String {
    let preferred_wire_api = wire_api_value(card.preferred_wire_api);
    let wire_api_field = if card.endpoints.len() > 1 {
        format!(
            r#"<div class="space-y-1"><label class="text-[12px] font-medium text-slate-600">Protocol</label><select class="w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 focus:outline-none focus:ring-2 focus:ring-slate-300" name="wire_api">{}</select><p class="text-[11px] text-slate-400 mt-1">Anthropic is preferred when both endpoints are available.</p></div>"#,
            card.endpoints
                .iter()
                .map(|endpoint| {
                    format!(
                        r#"<option value="{}"{}>{}</option>"#,
                        wire_api_value(endpoint.wire_api),
                        if endpoint.wire_api == card.preferred_wire_api {
                            " selected"
                        } else {
                            ""
                        },
                        wire_api_value(endpoint.wire_api),
                    )
                })
                .collect::<Vec<_>>()
                .join(""),
        )
    } else {
        format!(
            r#"<input type="hidden" name="wire_api" value="{}">"#,
            preferred_wire_api,
        )
    };
    let secret_field = if card.accepts_secret_input() {
        r#"<label class="form-control sm:col-span-2"><span class="text-[12px] font-medium text-slate-600">Secret</span><input class="w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 placeholder:text-slate-400 focus:outline-none focus:ring-2 focus:ring-slate-300" type="password" name="secret" placeholder="Store a local API key"></label>"#.to_string()
    } else {
        String::new()
    };
    let default_model = escape_html(card.current_model.as_deref().unwrap_or(""));
    format!(
        r##"<div class="rounded-xl bg-slate-50 p-4" x-data="{{ advanced: false }}">
  <form class="space-y-4" hx-post="/providers/curated/connect" hx-target="#provider-dashboard" hx-swap="outerHTML" hx-indicator="#provider-activity">
    <input type="hidden" name="provider_id" value="{provider_id}">
    <div class="flex items-center justify-between gap-3">
      <p class="text-[13px] text-slate-500">Connect or update this provider</p>
      <button class="text-[12px] text-slate-400 hover:text-slate-600 transition-colors" type="button" x-on:click="advanced = !advanced" x-text="advanced ? 'Less options' : 'More options'"></button>
    </div>
    <div class="space-y-1">
      <label class="text-[12px] font-medium text-slate-600" for="model-{provider_id}">Model</label>
      <input id="model-{provider_id}" class="w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 placeholder:text-slate-400 focus:outline-none focus:ring-2 focus:ring-slate-300" type="text" name="default_model" value="{default_model}" placeholder="Provider-specific model name">
    </div>
    {wire_api_field}
    <div class="grid gap-3 sm:grid-cols-2" x-show="advanced" x-cloak>
      <label class="form-control sm:col-span-2"><span class="text-[12px] font-medium text-slate-600">Base URL override</span><input class="w-full rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 placeholder:text-slate-400 focus:outline-none focus:ring-2 focus:ring-slate-300" type="url" name="base_url" placeholder="Optional custom base URL"></label>
      {secret_field}
    </div>
    <label class="flex items-center gap-2.5 cursor-pointer">
      <input class="checkbox checkbox-sm checkbox-accent" type="checkbox" name="set_as_default" checked>
      <span class="text-[13px] text-slate-600">Switch to this provider immediately</span>
    </label>
    <button class="rounded-full bg-slate-800 px-5 py-1.5 text-[13px] font-medium text-white hover:bg-slate-700 transition-colors" type="submit">{button_label}</button>
  </form>
</div>"##,
        provider_id = escape_html(&card.id),
        default_model = default_model,
        wire_api_field = wire_api_field,
        secret_field = secret_field,
        button_label = if card.is_configured {
            "Update"
        } else {
            "Connect"
        },
    )
}

fn render_custom_provider_note(card: &ProviderCard) -> String {
    format!(
        r#"<div class="rounded-lg border border-dashed border-slate-200 bg-slate-50/50 px-4 py-3 text-[13px] text-slate-500 leading-relaxed">
  Custom provider — <a href="/settings/custom-provider" class="underline decoration-slate-300 hover:text-slate-700 hover:decoration-slate-400 transition-colors">edit</a> <code class="text-[11px] text-slate-400">{}</code>
</div>"#,
        escape_html(&card.id),
    )
}

fn render_quick_actions(card: &ProviderCard) -> String {
    let model_chips = if card.known_models.is_empty() {
        String::new()
    } else {
        let chips: String = card
            .known_models
            .iter()
            .map(|model| {
                let is_active = card
                    .current_model
                    .as_deref()
                    .is_some_and(|m| m == *model);
                let active_class = if is_active {
                    "bg-slate-800 text-white border-slate-800"
                } else {
                    "bg-white text-slate-600 border-slate-200 hover:border-slate-300 hover:text-slate-800"
                };
                format!(
                    r##"<button class="text-[11px] font-mono px-2.5 py-[5px] rounded-full border {active_class} cursor-pointer transition-all" type="submit" name="model" value="{model}" form="select-model-{provider_id}">{model}</button>"##,
                    active_class = active_class,
                    model = escape_html(model),
                    provider_id = escape_html(&card.id),
                )
            })
            .collect();
        format!(
            r##"<div class="space-y-2">
      <p class="text-[11px] font-medium uppercase tracking-widest text-slate-400">Models</p>
      <div class="flex flex-wrap gap-1.5">{chips}</div>
    </div>"##,
            chips = chips,
        )
    };
    format!(
        r##"<div class="space-y-4 rounded-xl bg-slate-50 p-4">
  <form id="select-model-{provider_id}" hx-post="/providers/select-model" hx-target="#provider-dashboard" hx-swap="outerHTML" hx-indicator="#provider-activity">
    <input type="hidden" name="provider_id" value="{provider_id}">
  </form>
  {model_chips}
  <div class="flex items-center gap-2">
    <input class="flex-1 min-w-0 rounded-lg border border-slate-200 bg-white px-3 py-1.5 text-[13px] text-slate-700 placeholder:text-slate-400 focus:outline-none focus:ring-2 focus:ring-slate-300" type="text" name="model" placeholder="Or type a model name…" form="select-model-{provider_id}">
    <button class="shrink-0 rounded-full bg-slate-800 px-4 py-1.5 text-[13px] font-medium text-white hover:bg-slate-700 transition-colors" type="submit" form="select-model-{provider_id}">Use</button>
  </div>
  <div class="pt-2 border-t border-slate-200/60">
    <form hx-post="/providers/disconnect" hx-target="#provider-dashboard" hx-swap="outerHTML" hx-indicator="#provider-activity">
      <input type="hidden" name="provider_id" value="{provider_id}">
      <button class="text-[12px] text-red-400 hover:text-red-600 transition-colors" type="submit">Disconnect provider</button>
    </form>
  </div>
</div>"##,
        provider_id = escape_html(&card.id),
        model_chips = model_chips,
    )
}

fn render_status_badges(card: &ProviderCard) -> String {
    let mut badges = Vec::new();
    if card.is_current {
        badges.push(r#"<span class="bg-slate-900 text-white text-[11px] font-medium px-2.5 py-0.5 rounded-full">Current</span>"#.to_string());
    }
    if card.is_configured {
        badges.push(r#"<span class="bg-emerald-50 text-emerald-600 text-[11px] font-medium px-2.5 py-0.5 rounded-full">Configured</span>"#.to_string());
    }
    if card.has_stored_secret {
        badges.push(r#"<span class="bg-amber-50 text-amber-600 text-[11px] font-medium px-2.5 py-0.5 rounded-full">Secret</span>"#.to_string());
    }
    if !card.is_curated {
        badges.push(r#"<span class="bg-slate-100 text-slate-500 text-[11px] font-medium px-2.5 py-0.5 rounded-full">Custom</span>"#.to_string());
    }
    badges.join("")
}

fn render_endpoint_badge(
    wire_api: WireApi,
    base_url: Option<&str>,
    supports_websockets: bool,
) -> String {
    let api_label = wire_api_value(wire_api);
    let url_part = base_url
        .map(|u| format!(r#"<span class="text-slate-400 mx-1">·</span><span class="text-slate-400">{}</span>"#, escape_html(u)))
        .unwrap_or_default();
    let ws_part = if supports_websockets {
        r#"<span class="text-slate-400 mx-1">·</span><span class="text-emerald-500">ws</span>"#
    } else {
        ""
    };
    format!(
        r#"<span class="inline-flex items-center text-[11px] font-mono bg-slate-50 rounded-md px-2 py-1 text-slate-600">{api_label}{url_part}{ws_part}</span>"#,
        api_label = escape_html(api_label),
        url_part = url_part,
        ws_part = ws_part,
    )
}

fn render_flash(flash: &FlashMessage) -> String {
    let (bg, border, text_color) = match flash.tone {
        FlashTone::Success => ("bg-emerald-50", "border-emerald-200", "text-emerald-800"),
        FlashTone::Error => ("bg-red-50", "border-red-200", "text-red-800"),
    };
    format!(
        r#"<div class="rounded-xl border {border} {bg} px-5 py-4 {text_color}"><p class="text-sm font-medium">{title}</p><p class="text-[13px] mt-0.5 opacity-80">{message}</p></div>"#,
        border = border,
        bg = bg,
        text_color = text_color,
        title = escape_html(&flash.title),
        message = escape_html(&flash.message),
    )
}

fn auth_kind_label(auth_kind: WebAuthKind) -> &'static str {
    match auth_kind {
        WebAuthKind::ManagedOpenAi => "Managed OpenAI session",
        WebAuthKind::ApiKey => "API key",
        WebAuthKind::Aws => "AWS credentials",
        WebAuthKind::None => "No auth",
    }
}

fn wire_api_value(wire_api: WireApi) -> &'static str {
    match wire_api {
        WireApi::Responses => "responses",
        WireApi::AnthropicMessages => "anthropic-messages",
        WireApi::OpenAiChatCompletions => "openai-chat-completions",
    }
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}
