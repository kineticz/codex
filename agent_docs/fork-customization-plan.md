# Fork Customization Plan

## Doel

Dit document beschrijft een implementatieplan voor deze Codex-fork met de volgende doelen:

1. Ondersteuning toevoegen voor extra model providers via `/connect`.
2. Anthropic-compatible API ondersteunen, met hogere prioriteit dan OpenAI-compatible API wanneer beide beschikbaar zijn.
3. OpenAI-compatible Chat Completions ondersteunen voor third-party providers die dat nog gebruiken.
4. Een webinterface bouwen met Axum + HTMX + Alpine.js + DaisyUI + Tailwind.
5. Wijzigingen in bestaande upstream-code tot het minimum beperken.
6. De fork zo organiseren dat syncen met upstream eenvoudig blijft.

## Status

1. Fase 1 t/m 5 zijn geïmplementeerd.
2. Fase 6 heeft nu een werkende eerste `/connect` slice in de TUI.
3. Fase 7 heeft nu een werkende web-UI slice via een additive `codex-provider-web` binary binnen `codex-app-server`, inclusief chat-first homepage, settings-pagina voor providerbeheer, read-only threadbrowser/transcriptpaneel, basic prompt submit en eventgedreven live refresh voor web-gestarte turns.
4. Een eventuele latere extractie naar een aparte crate blijft mogelijk als de websurface breder wordt.

## Vastgelegde keuzes

- Voeg nieuwe functionaliteit bij voorkeur toe in nieuwe crates in plaats van bestaande kernmodules uit te breiden.
- Houd first-party OpenAI op de bestaande Responses/OpenAI-auth flow.
- Gebruik Chat Completions alleen als compatibiliteitslaag voor third-party providers zoals DeepSeek.
- Kies automatisch voor de Anthropic-compatible API wanneer een provider meerdere compatibele API's aanbiedt en de gebruiker geen expliciete `wire_api` heeft gekozen.
- Laat expliciete configuratie altijd winnen van automatische prioriteitslogica.
- Bewaar third-party provider secrets in een aparte store, niet in de bestaande `auth.json` flow.
- Laat `/connect` in de eerste versie schrijven naar globale user config.
- Lever de eerste web-UI versie op met een chat-first homepage, providerbeheer via settings, model/session-status, basic chat submission en eventgedreven transcriptrefresh.
- Bied zowel een gecureerde providercatalogus als een generieke custom-provider flow aan.

## Hoofdarchitectuur

De aanbevolen vorm voor deze fork is:

1. Een nieuwe `provider-connect` crate voor providercatalogus, aliases, connect/disconnect-logica, credential storage en config-updates.
2. Een nieuwe `provider-compat` crate voor wire-protocol adapters naar Anthropic Messages en OpenAI-compatible Chat Completions.
3. Een additive websurface die in de eerste versie als aparte binary naast `codex-app-server` leeft en providerbeheer via Axum + HTMX aanbiedt.
4. Alleen kleine, doelgerichte hooks in bestaande upstream-bestanden voor dispatch, wire-api selectie, auth-resolutie en TUI-integratie.

Deze aanpak houdt de fork-addities grotendeels naast upstream in plaats van midden in bestaande controlepaden.

## Faseplan

### Fase 1: Stabiliseer de extensieseam

Breid de bestaande `WireApi` representatie uit zodat providerconfig meer kan uitdrukken dan alleen `responses`.

Werk bij:

1. `codex-rs/model-provider-info/src/lib.rs`
2. `codex-rs/config/src/thread_config/remote.rs`
3. `codex-rs/config/src/thread_config/proto/codex.thread_config.v1.proto`
4. Gegenereerde schema-artifacts zoals `codex-rs/core/config.schema.json`

Nieuwe wire-api waarden:

1. `responses`
2. `anthropic-messages`
3. `openai-chat-completions`

Belangrijke regel: deze fase verandert nog niets aan de bestaande runtime-flow voor `responses`; de nieuwe paden blijven opt-in.

### Fase 2: Voeg een `provider-connect` crate toe

Voeg een nieuwe crate toe op `codex-rs/provider-connect/` die eigenaar wordt van:

1. Providerdefinities, provider aliases en default endpoints.
2. Env-var hints en standaard auth-instructies.
3. Curated providercatalogus.
4. Generieke custom-provider definitie.
5. Prioriteitslogica tussen meerdere compatibele API-oppervlakken.
6. Provider secret storage.
7. Config patch helpers voor globale user config.

Aanbevolen prioriteitsregel:

1. Expliciete `wire_api` uit config of connect-flow wint altijd.
2. Anders: `anthropic-messages` boven `responses`.
3. Anders: `responses` boven `openai-chat-completions`.

Voorbeeldproviders die hier als curated entries kunnen landen:

1. Anthropic
2. OpenAI
3. DeepSeek
4. OpenRouter
5. Groq
6. Gemini-compatible indien relevant
7. Z.AI / GLM
8. Ollama
9. LM Studio

### Fase 3: Voeg een `provider-compat` crate toe

Voeg een nieuwe crate toe op `codex-rs/provider-compat/` met additive runtime adapters voor:

1. Anthropic Messages API
2. OpenAI-compatible Chat Completions API

Belangrijk ontwerpprincipe: normaliseer deze adapters naar hetzelfde interne stream/event contract dat de rest van Codex al gebruikt.

Praktisch betekent dat:

1. De bestaande `ResponseStream` en `ResponseEvent` vormen het interne contract.
2. Nieuwe clients/adapters vertalen provider-specifieke streaming events naar die bestaande eventlaag.
3. De rest van de thread/runtime-flow hoeft daardoor niet fundamenteel herschreven te worden.

Deze crate moet ook modelcatalogus-ondersteuning bevatten, omdat de huidige `/models` flow sterk OpenAI-compatibel is. Voor providers zonder bruikbare `/models` endpoint zijn twee paden nodig:

1. Een provider-specifieke model list adapter.
2. Een statische of gecachete catalogus uit de curated providerdefinitie.

### Fase 4: Haak de nieuwe runtime in met minimale upstream-diffs

Beperk wijzigingen in bestaande upstream-bestanden tot smalle hook-punten:

1. `codex-rs/model-provider/src/provider.rs`
2. `codex-rs/model-provider/src/auth.rs`
3. `codex-rs/model-provider/src/models_endpoint.rs`
4. `codex-rs/core/src/thread_manager.rs`

Doel van deze hooks:

1. Bepalen welke provider-runtime gebruikt moet worden.
2. Bepalen welke auth-resolutie geldt.
3. Bepalen welke modelcatalogus-bron gebruikt moet worden.
4. Bepalen welke wire adapter actief is.

Gebruik provider capabilities om unsupported features vroeg af te schakelen in plaats van laat te laten falen. Denk aan:

1. Web search
2. Image generation
3. Realtime/audio
4. Responses WebSocket transport

### Fase 5: Voeg gedeelde provider-RPC's toe aan app-server v2

Voeg nieuwe v2 app-server methodes toe zodat TUI en web-UI exact dezelfde backend contracten delen.

Aanbevolen RPC-oppervlak:

1. `provider/list`
2. `provider/read`
3. `provider/connect`
4. `provider/disconnect`
5. `provider/default/set`

De connect-flow moet minimaal ondersteunen:

1. Provider kiezen
2. Base URL overschrijven
3. API key of andere bearer credential opslaan
4. Eventueel expliciet `wire_api` kiezen
5. Default model kiezen
6. Active provider/model in user config zetten

Aanbevolen implementatiepatroon:

1. Nieuwe protocoltypes in `codex-rs/app-server-protocol/src/protocol/v2/`
2. Nieuwe request processors in `codex-rs/app-server/src/request_processors/`
3. Geen parallel, los backendpad voor de web-UI bouwen

### Fase 6: Voeg `/connect` toe aan de TUI

Breid de bestaande slash-command infrastructuur uit in:

1. `codex-rs/tui/src/slash_command.rs`
2. `codex-rs/tui/src/bottom_pane/slash_commands.rs`
3. `codex-rs/tui/src/chatwidget/slash_dispatch.rs`

Aanbevolen UX:

1. `/connect` opent een provider picker.
2. `/connect <provider-id>` opent direct de setup-flow voor die provider.
3. De flow kan providersecret opslaan en optioneel direct de actieve provider/model instellen.
4. Bij providers met meerdere compatibiliteitslagen moet de UI duidelijk tonen welke wire-api gekozen wordt en waarom.

Wat uit Clara bruikbaar is als referentie:

1. Provider aliases
2. Credential resolution cascade
3. Beknopte providerhelp
4. Curated providerlijst

Wat niet nodig is:

1. Een brede herbouw van de hele TUI command-architectuur
2. Onnodige refactors buiten de `/connect` flow

### Fase 7: Voeg de eerste web-UI slice toe

De eerste slice mag additive blijven en hoeft niet direct een aparte crate te zijn zolang de diff klein blijft en upstream sync eenvoudig blijft.

Gebruik:

1. Axum voor routing en server bootstrap
2. HTMX voor server-driven partial updates
3. Alpine.js voor kleine client-side interacties
4. Tailwind + DaisyUI voor styling

Eerste implementatiekeuze in deze fork:

1. Een additive `codex-provider-web` binary binnen `codex-rs/app-server/`
2. Hergebruik van bestaande provider-connect configuratie- en secretlogica
3. Geen brede verbouwing van de bestaande app-server transportlagen

Referentiepatroon uit `pts_paw`:

1. Axum route-setup
2. Server-rendered templates
3. HTMX partial endpoints
4. Static asset serving
5. Gescheiden frontend build pipeline

MVP-scope voor de eerste webversie:

1. Provider beheren en verbinden
2. Actieve provider/model/session-status tonen
3. Threadlijst tonen
4. Transcript tonen
5. Prompt submitten
6. Streaming assistant output tonen

Huidige voortgang binnen deze scope:

1. Providerbeheer is geïmplementeerd.
2. Session-status en actieve provider/modelweergave zijn geïmplementeerd.
3. Threadlijst en read-only transcriptweergave zijn geïmplementeerd.
4. Basic prompt submit is geïmplementeerd.
5. De homepage is nu chat-first; providerbeheer zit achter een settings-knop in plaats van op de landingspagina.
6. Web-gestarte actieve turns krijgen nu eventgedreven live refresh van het threadpaneel; andere actieve threads vallen terug op basic HTMX polling.
7. Echte token-level streaming output blijft de eerstvolgende webstap.

Uitgesteld naar later:

1. Geavanceerde approvals-schermen
2. Tool dashboards
3. Uitgebreide transcript controls
4. Zwaardere admin-features

### Fase 8: Hardening, tests en merge hygiene

Voeg gerichte tests toe voor:

1. Nieuwe `WireApi` waarden en validatie
2. Remote thread-config round-trip
3. Provider secret resolution
4. Compat stream-normalisatie
5. Model list adapters
6. App-server provider RPC's
7. TUI `/connect` flow
8. Web-UI smoke flows

Documenteer daarnaast expliciet welke bestanden upstream-conflicthotspots zijn.

## Belangrijkste conflict-hotspots bij upstream sync

Houd bij rebases extra aandacht op:

1. `codex-rs/model-provider-info/src/lib.rs`
2. `codex-rs/model-provider/src/provider.rs`
3. `codex-rs/model-provider/src/auth.rs`
4. `codex-rs/model-provider/src/models_endpoint.rs`
5. `codex-rs/config/src/thread_config/remote.rs`
6. `codex-rs/config/src/thread_config/proto/codex.thread_config.v1.proto`
7. App-server-protocol v2 registratiefiles
8. App-server request-processor registratiefiles
9. `codex-rs/tui/src/slash_command.rs`
10. `codex-rs/tui/src/bottom_pane/slash_commands.rs`
11. `codex-rs/tui/src/chatwidget/slash_dispatch.rs`

De rest van de forklogica hoort bij voorkeur in nieuwe crates of nieuwe modules te blijven.

## Relevante bestaande bestanden

Codex-referenties:

1. `codex-rs/model-provider-info/src/lib.rs`
2. `codex-rs/model-provider/src/provider.rs`
3. `codex-rs/model-provider/src/auth.rs`
4. `codex-rs/model-provider/src/models_endpoint.rs`
5. `codex-rs/core/src/thread_manager.rs`
6. `codex-rs/codex-api/src/endpoint/responses.rs`
7. `codex-rs/codex-api/src/sse/responses.rs`
8. `codex-rs/config/src/thread_config/remote.rs`
9. `codex-rs/config/src/thread_config/proto/codex.thread_config.v1.proto`
10. `codex-rs/app-server-protocol/src/protocol/v2/model.rs`
11. `codex-rs/app-server-protocol/src/protocol/v2/account.rs`
12. `codex-rs/app-server/src/request_processors/account_processor.rs`
13. `codex-rs/app-server-client/src/lib.rs`
14. `codex-rs/tui/src/slash_command.rs`
15. `codex-rs/tui/src/bottom_pane/slash_commands.rs`
16. `codex-rs/tui/src/chatwidget/slash_dispatch.rs`

Referentierepo's:

1. `/home/admin/projects/pt/clara` voor curated provider flows en `/connect`-achtige UX
2. `/home/admin/projects/pt/pts_paw` voor Axum + HTMX + Alpine + DaisyUI + Tailwind patroon

## Validatiestrategie

Na implementatie per fase:

1. `cargo test -p codex-model-provider-info`
2. `cargo test -p codex-config`
3. `cargo test -p codex-model-provider`
4. `cargo test -p codex-api`
5. `cargo test -p codex-app-server-protocol`
6. `cargo test -p codex-app-server`
7. `cargo test -p codex-tui`
8. `cargo test -p codex-web-ui`

Aanvullend wanneer relevant:

1. `just write-config-schema`
2. `just write-app-server-schema`
3. `just fmt`

Als wijzigingen ook gedeelde crates zoals `core`, `protocol` of andere brede workspace-lagen raken, is het verstandig om pas daarna een volledige workspace test-run te doen.

## Open vragen

Er zijn momenteel geen open vragen meer. De belangrijkste productkeuzes voor de eerste implementatie zijn vastgelegd in dit plan.