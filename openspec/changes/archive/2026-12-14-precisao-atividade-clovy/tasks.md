# Tasks

**Objetivo** — tornar auditável a passagem do registro local ao relatório mensal do agente. O primeiro incremento é a seção 1. A seção 2 depende de 1, a 3 de 2, as seções 4 e 5 de 3, a 6 de 4 e 5, a 7 de 6 e a 8 de todas. O comparador de CSV (7.1) pode começar após 5. Alterações no gravador Windows ficam separadas.

**Como verificar cada entrega** — primeiro reproduzir a falha, depois provar a correção com a mesma entrada sintética. Caminhos Rust relativos a `src-tauri/src/`. Executar `cargo test --manifest-path src-tauri/Cargo.toml --locked FILTRO` pelo módulo ou teste indicado no host compatível, com dois jobs e sccache. Para interface, usar `pnpm exec vitest run --configLoader=runner src/test/ARQUIVO` nos testes citados, `pnpm check` e `pnpm typecheck`. Manter testes e documentação do comportamento junto à respectiva entrega. Mac somente no Mac-mini-M1-Dev com identificador isolado. Windows nativo em ambiente de teste isolado. Implementação e verificações portáteis no Mac-mini-M1-Dev com Codex GPT-6.3-Astra. Sem dados de produção, instalação pessoal, chaves reais ou mudanças de configuração do dono.

**Casos críticos** — consentimento revogado durante captura (1.2), relógio regressivo e sobreposição (2.3), dois projetos homônimos (3.1), exclusão antes do recálculo (5.2), continuação após perda de autorização (6.1). Critérios e contratos completos em [design.md](design.md) e [specs](specs/).

## 1. Confiabilidade e captura parcial

- [x] 1.1 Registrar saúde, indisponibilidade e retomada sem perda de preferências.
  Em `activity/{store,engine,mod}.rs` e novo `health.rs`, migrar intervalos cifrados e expor ciclo, gravação e processamento. Testar em `activity::engine` travamento de 60 s, escrita indisponível, recuperação sem duplicatas e abertura de base anterior. Documentar em `docs/activity-capture.md`.
- [x] 1.2 Permitir níveis independentes e continuidade somente quando escolhida.
  Implementar `resolve_level` em `activity/{schedule,settings,filter,engine}.rs`. Provar por matriz de permissões que nenhuma janela privada, incerta ou ignorada passa pela troca de nível. Verificar revogação entre leitura e persistência, pausa, opt-out e dois reinícios. Preservar configuração completa e testar restauração.
- [x] 1.3 Expor cobertura e alerta acionável em Hoje, Configurações e menu.
  Adaptar `menu_bar.rs`, `src/lib/activity-capture.ts`, `ActivitySettingsSection.tsx` e `ActivityTimelineView.tsx`. Em `activity-settings.test.tsx` e `activity-timeline-lifecycle.test.tsx` comprovar nível real, aviso único, atalho de permissão, pausa temporária e retomada condicionada. Windows não recebe instrução de macOS.
- [x] 1.4 Registrar trocas breves e eventos de bloqueio sem duplicar amostras.
  Conectar `activity/platform.rs`, `macos/mod.rs`, `windows/window.rs` e `input.rs`. Em `activity::timeline::builder` provar A → B por 600 ms → A, evento duplicado, atraso e estouro diagnosticado da fila. Conferir as transições nos dois adaptadores nativos.

## 2. Presença, simultaneidade e tempo

- [x] 2.1 Medir separadamente visibilidade, áudio e microfone por app.
  Criar `activity/parallel.rs` e adaptar as plataformas com estados opcionais. Testar visível, oculto, dispositivo ausente, ditado e exclusão. Demonstrar zero comandos de gravação e zero conteúdo de áudio persistido pelo coletor.
- [x] 2.2 Distinguir interação, leitura, supervisão, reunião, execução e lacuna.
  Ajustar `activity/timeline/{builder,etl,categorize}.rs`. Testar 12 min de texto automático sem entrada, leitura estática, áudio isolado, pausa, bloqueio Windows e falta de permissão com ditados posteriores. Comprovar recuo à última entrada e categoria desconhecida quando cabível.
- [x] 2.3 Unificar cobertura e totais por intervalo sem somar faixas paralelas.
  Implementar `aggregate` em `activity/timeline/{stats,db,mod}.rs`. Provar 30 min em primeiro plano com 18 min paralelos, casos de 60%, 40% e 70% do contrato, zero elegível, dias de 23 e 25 horas, relógio regressivo e retomada do cursor. Atualizar `docs/activity-timeline.md`.
- [x] 2.4 Navegar pelas faixas ou por lista até o detalhe autorizado.
  Integrar `src/lib/activity-timeline.ts` e `src/components/activity-timeline/{lanes.ts,TimelineStats.tsx,TimelineSessionDetail.tsx,ActivityTimelineView.tsx}`. Provar seleção por teclado e ponteiro, foco visível, ausência de dependência exclusiva de cor e paridade de totais em `activity-timeline.test.tsx` e `activity-timeline-dst.test.tsx`.

## 3. Projetos e interpretação corrigível

- [x] 3.1 Resolver a identidade de projeto com origem consultável.
  Em `activity/timeline/context.rs` e novo `activity/attribution.rs`, testar pasta autorizada, raiz aninhada, nomes iguais, documento ausente, URL em edição, remoção de parâmetros e conflito sem vencedor. Conferir referências opacas na saída do teste.
- [x] 3.2 Relacionar Zeron e Aside a tarefas somente com fontes verificadas.
  Em `activity/sources/`, implementar adaptadores de `SourceEvent` para conversa, página, execução, espera, comando redigido, aprovação e resultado. Provar com fixture autorizada cada identidade disponível e desabilitar o caminho sem suporte. Testar que título sozinho não atribui execução nem transforma uma troca em distração.
- [x] 3.3 Relacionar repositório, PR, item do Linear e conversa opcional do Telegram.
  Reaproveitar `connectors/{github,linear}.rs` e `coding_agents/`. Testar com conectores simulados e sessão identificável permitida, revogação por fonte, leitura sem corpo de conversa, perfil diferente e falha offline. Atualizar `docs/coding-agent-sessions.md`.
- [x] 3.4 Agrupar por objetivo e controlar sessões intencionais.
  Criar `activity/timeline/blocks.rs` e integrar `WorkstreamTimeline.tsx`. Cobrir desvios de 45, 119 e 120 s, interrupção maior que 5 min, objetivo diferente confirmado, início manual, prazo, suspensão, reinício e desfazer. Provar que sessão intencional não aciona o gravador.
- [x] 3.5 Corrigir registros, dividir e unir intervalos e simular regras antes de salvar.
  Criar `activity/rules.rs` e componentes de correção junto a `TimelineSessionDetail.tsx`. Em `src/test/activity-rules.test.tsx` e testes Rust de regras, provar precedência manual, múltiplas etiquetas, conflito, sugestão recusada, recálculo retroativo ou futuro e desfazer sem dupla contagem. Documentar exemplos em `docs/activity-timeline.md`.

## 4. Relatórios, metas e calendário

- [x] 4.1 Dar precedência ao tempo comprovado no relatório por hora.
  Em `day_intelligence/{hour,workstreams,pipeline}.rs`, reservar segundos atribuídos, normalizar apenas o saldo permitido e preservar o restante desconhecido. Testar 30 + 6 + 6 min, relatório antigo, fração inferior a um minuto e funcionamento dos totais sem provedor. Atualizar `docs/day-intelligence.md`.
- [x] 4.2 Apresentar metas, blocos de foco e tendências comparáveis.
  Criar `day_intelligence/trends.rs` e integrar `DaySummaryPanel.tsx`. Testar 24/25 minutos, metas mínimas e máximas, interrupções, retornos, mapa horário, comparação diária até anual e períodos com cobertura desigual em `day-intelligence.test.tsx` e `pipeline_tests.rs`.
- [x] 4.3 Comparar agenda autorizada e atividade observada.
  Usar `connectors/google.rs` e adaptador local de agenda quando disponível em `day_intelligence/sources.rs`. Validar frente a calendário simulado, fuso, convite cancelado, compromisso sem participação, conflito, permissão negada e desconexão. Não persistir descrição ou alterar evento.
- [x] 4.4 Mostrar entregas, reaberturas e concordância com amostras revisadas.
  Integrar `day_intelligence/{summary,db,pipeline}.rs` e `WorkstreamDetail.tsx`. Provar conclusão do agente sem validação, nova tentativa sem reabertura, correção posterior, 16 acertos em 20 avaliados e cinco pendentes. Sem referência comparável, não mostrar tempo economizado.

## 5. Retenção e memória por projeto

- [x] 5.1 Separar prazos dos registros, das projeções e dos resumos.
  Alterar `activity/{settings,store}.rs` e a seção de atividade. Testar herança do prazo anterior, escolha de 12 e 24 meses, prévia e cancelamento de redução, corte imediato e limpeza incremental respeitando cursor. Verificar que texto e identificadores sensíveis não sobrevivem ao prazo bruto. Atualizar `docs/activity-capture.md`.
- [x] 5.2 Manter histórico longitudinal com referências revogáveis.
  Criar `day_intelligence/history.rs` e indexar dependências em `day_intelligence/db.rs`. Testar mudanças de data, perfil, autoridade e exclusão explícita antes de recálculo. Verificar busca, evidências, resumos, cache e restauração após reinício. Documentar em `docs/day-intelligence.md`.
- [x] 5.3 Controlar a retenção de ditados por perfil em todos os consumidores.
  Unificar o corte em `db/repositories.rs` e aplicá-lo em `day_intelligence/sources.rs`, `mcp_server/tools/{read,dictation,notes}.rs`, busca, configuração e limpeza. Testar 7/30/90 dias, aumentar após expiração sem ressuscitar dados, recusar ID antigo, respeitar outro perfil e preservar reinserção. Atualizar `docs/dictation.md`.

## 6. Relatórios consultáveis por agentes

- [x] 6.1 Paginar o histórico sem perder sessões ou detalhes de resumos.
  Em `activity/timeline/agent_tools.rs` e `mcp_server/tools/read.rs`, implementar cursor vinculado a corte, filtros e autorização. Testar 2.198 sessões com lacunas, empates, limite por bytes, registro novo, sessão cruzando meia-noite, troca de perfil, revogação e cliente antigo. Conferir conjunto de IDs e total recortado.
- [x] 6.2 Expor saúde, relatório, histórico e evidências no MCP.
  Registrar `get_capture_health`, `get_activity_report`, `get_project_history` e `get_activity_evidence` em `mcp_server/{tools,protocol.rs,wire_names.rs}`. Provar em `mcp_server/tests.rs` e `tools/read_tests.rs` coerência com Hoje, exemplos de consulta, cobertura por fonte, captura desligada, leitura restrita e referência inválida.
- [x] 6.3 Expor foco, trocas, agentes, retrabalho e tendências.
  Adicionar `get_focus_patterns`, `get_context_switches`, `get_agent_productivity`, `get_rework_analysis` e `get_behavior_trends` no mesmo catálogo. Em `mcp_server/transport_tests.rs` validar as cinco chamadas pelo relay, sem mudança de dados ou chamada paga. Atualizar `docs/mcp-server.md` com parâmetros, paginação e exemplos das nove ferramentas.

## 7. Interoperabilidade opcional

- [x] 7.1 Comparar por CSV sem acessar bancos do Trace.
  Criar `activity/exchange/trace.rs` e prévia de comparação em Configurações. Testar CSV 0.2.1 sintético com aspas, campos multilinha, erro de duração, fuso, sobreposição e conflito. Conferir que cancelar deixa zero gravações. Documentar limites e formato em `docs/activity-capture.md`.
- [x] 7.2 Complementar exclusivamente lacunas permitidas e desfazer por lote.
  Criar `activity/exchange/batches.rs`. Provar 10 min locais + 5 importados, reimportação idempotente, preferência por evidência local posterior, linha privada recusada, falha transacional, exclusão anterior e desfazer sem afetar dado local nem outro lote.
- [x] 7.3 Consultar e exportar pelo CLI de leitura.
  Em `bin/clovy_mcp.rs` e novo `mcp_server/report_cli.rs`, integrar as quatro vistas do desenho. Provar em processo isolado filtros, JSON, CSV seguro, texto, travessia de páginas, erro parcial e modo stdio original sem subcomando. Atualizar `docs/mcp-server.md` com exemplo executado em fixture.

## 8. Prova de integração

- [x] 8.1 Reconciliar 30 dias sintéticos na interface, no MCP e na CLI.
  Usar um conjunto com 8 datas com tela, 2 parciais, 7 dias de ditados, 2.198 sessões, 2 perfis, evento de agente sobreposto e lacuna após revogação. Comparar IDs, milissegundos e limitações contra gabarito independente, sem duplicatas ou vazamentos. Repetir após correção, expiração e reversão do lote.
- [x] 8.2 Qualificar as plataformas nativas e a migração em ambiente isolado.
  No Mac-mini-M1-Dev e no Windows de teste verificar transições reais, reinício, suspensão, idioma, tema, teclado e ausência de disparos de gravação. Comparar CPU, memória, bytes/h e atraso antes e depois no mesmo roteiro. Conferir recuperação de migração interrompida e leitura legada. Registrar evidências por plataforma e qualquer fonte não qualificada, sem marcar como comprovado o que ficou indisponível.

## 9. Qualificação e publicação

- [x] 9.1 Verificar o candidato isolado e resolver os bloqueios dos testes.
  Partir de main v0.1.19 e incorporar apenas a entrega de atividade verificada. Usar pnpm version:bump para a próxima versão disponível. Reproduzir e resolver somente os bloqueios da verificação, preservando a semântica de entrega incerta e a reconexão sem repetição do MCP. Exigir make verify com êxito no Mac Mini e registrar as provas de compilação e os testes nativos por sistema. Manter fora da revisão configurações locais e alterações de gravação do Windows.
- [x] 9.2 Integrar a revisão aprovada e publicar para macOS e Windows.
  Depois da qualificação nativa e da suíte, conferir os testes afetados, builds e gitleaks do conteúdo preparado. Verificar versão, revisão e disponibilidade da tag, enviar main e a tag sem reescrever histórico e acompanhar o fluxo release.yml do repositório até a publicação. Não instalar no computador pessoal.
- [x] 9.3 Conferir a distribuição e fechar a entrega.
  Conferir o commit da tag, DMG universal, instalador x64, arquivos do atualizador com assinaturas e latest.json público da mesma versão, validar os downloads e registrar os comprovantes. Arquivar a mudança aprovada, sincronizar e limpar apenas os recursos exclusivos da tarefa.
