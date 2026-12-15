# Design

## Context

A linha de base é o Clovy 0.1.19. `activity/schedule.rs` exige Acessibilidade e Gravação de Tela no Mac. O motor amostra a cada dois segundos. `timeline/builder.rs` usa mudanças de texto como sinal útil e pode classificar lacunas sem quadros como `sleep`. `stats.rs` soma sessões em `focused_ms`. `day_intelligence/hour.rs` reparte o total por pesos do modelo. `timeline/agent_tools.rs` limita a resposta a 300 sessões e 300 lacunas. Os sete dias de ditados têm corte próprio em `db/repositories.rs`.

Há dois conflitos relevantes. A especificação de captura atual impede coletar sem as permissões obrigatórias e a de classificação manda usar ocioso/pessoal quando a confiança é baixa. Os deltas propõem autorização por nível e categoria desconhecida. A mudança aberta `default-capture-and-session-mcp` trata inicialização e escolhas já salvas. Preservar seus controles, tarefas pendentes e bloqueio padrão. Na integração, conferir a ordem dos deltas de permissão para o nível escolhido. Preservar a área de trabalho de `deteccao-reuniao-windows`, o contrato do broker e os ajustes de apresentação já existentes.

Referências públicas usadas para comparar comportamentos, sem incorporar código do Trace.

- [Captura 0.2.1](https://github.com/lxyeternal/Trace/blob/v0.2.1/Sources/Trace/Capture/ActivityWatcher.swift), [faixas](https://github.com/lxyeternal/Trace/blob/v0.2.1/Sources/TraceCore/Models.swift) e [regras](https://github.com/lxyeternal/Trace/blob/v0.2.1/Sources/TraceCore/Tagging.swift).
- [Blocos e CSV](https://github.com/lxyeternal/Trace/blob/v0.2.1/Sources/TraceCore/Analyzer.swift), [projetos e foco](https://github.com/lxyeternal/Trace/blob/v0.2.1/Sources/TraceCore/Insights.swift) e [recursos posteriores à versão instalada](https://github.com/lxyeternal/Trace/blob/v0.4.4/CHANGELOG.md).

## Goals / Non-Goals

Cada número precisa indicar período, origem e limite. Um usuário pode reconstruir uma sessão, contestar uma classificação e conferir no MCP o efeito de uma correção. As primeiras três etapas entregam valor offline, sem provedor ou conta. A primeira é o menor incremento recomendável.

Ficam fora da mudança novos gatilhos de gravação, revisão linguística dos ditados, sincronização automática entre máquinas, interpretação de saúde, medição de atenção por câmera, instalação do Trace e inscrição automática em clientes MCP. O usuário autorizou a implementação e as provas em ambiente isolado no Mac-mini-M1-Dev com Codex GPT-6.3-Astra. Em 14 de dezembro de 2026 o usuário autorizou prosseguir com os testes e publicar a versão para macOS e Windows após a aprovação. Usar o Mac Mini para o aplicativo Mac e a VM Windows 11 de QA para a prova nativa de Windows. Limitar a confiança temporária ao certificado de teste da VM e removê-lo com a chave ao final. Não usar identidade pessoal, instalar driver de áudio nem alterar permissões do dono.

## Decisions

### 1. Coleta e disponibilidade

Em `src-tauri/src/activity/`, implementar `resolve_level(settings, permissions, eligibility) -> CaptureDecision`. Persistir nível solicitado, autorização de continuidade e opções por campo. O estado efetivo é calculado em cada ciclo. Uma única permissão global facilita implementação, mas cria perda completa. A barreira abaixo vale antes de ler conteúdo e novamente antes de persistir.

| Nível | Dados permitidos | Condição |
| --- | --- | --- |
| Básico | App, hora, duração e inatividade do sistema | Seleção ou continuidade aceita e elegibilidade verificável |
| Contextual | Também título, identificador de documento, raiz de projeto e URL sem parâmetros, fragmento ou credenciais | Acessibilidade no Mac, documento confiável no Windows |
| Inteligente | Também texto de acessibilidade e OCR local em memória | Pré-requisitos atuais para conteúdo em cada sistema |

Sem continuidade escolhida prevalece o bloqueio vigente. Nunca elevar o nível além da escolha. Monitoramento de Entrada continua opcional e sem teclas literais. Pausas, captura desligada, horários, privacidade, DRM, falta de chave e baixo espaço prevalecem. Quando for impossível confirmar privacidade ou domínio, omitir janela e sinais associados, inclusive faixas secundárias. Limpar buffers nas transições. Sem permissões, nenhum pedido automático insistente.

Guardar intervalos de estado compactados em `capture_intervals` no SQLCipher, com origem, motivo, nível e relógio. Separar `lastTickAt`, `lastStoredAt` e `processedThrough`. Um observador fora do laço identifica 60 s sem progresso esperado. Perda de permissão conhecida dispara aviso no ciclo seguinte. Deduplicar até recuperar. Retentar só erros transitórios com esperas de 2, 5, 15 e depois 60 s. Se o banco falhar, manter apenas diagnóstico sem conteúdo em memória e sinalizar o buraco desconhecido após reinício. Sem apagar ou recriar a base. No menu, oferecer o ajuste necessário e pausa de 15 min com retomada condicionada.

Manter o ciclo de 2 s como reconciliação. Eventos de troca e bloqueio dos adaptadores macOS e Windows entram em fila limitada, ordenados por relógio monotônico e sequência por dispositivo. Registrar de imediato a fronteira permitida, sem OCR síncrono no evento. Coalescer repetições. Encerrar no instante real da troca, inclusive abaixo de dois segundos. Sob perda de eventos marcar qualidade reduzida. Amostrar visibilidade opcional a cada 10 s e estados de áudio por app a cada ciclo quando suportados. Não abrir fluxo de áudio. Usar `parallel_intervals` fora da contagem de primeiro plano.

### 2. Contrato de tempo e cobertura

Usar UTC e intervalos semiabertos `[from,to)` recortados pelo fuso escolhido, inclusive dias de 23 ou 25 horas. Calcular em milissegundos e arredondar na saída. Um único `aggregate(range, scope, revision) -> ActivityReport` alimenta Hoje, resumo, MCP e CLI.

- Período elegível = recorte pedido até agora menos união de pausas intencionais, períodos fora de horário, exclusões conhecidas, desligamento explícito e bloqueio ou suspensão confirmados. Falhas e períodos desconhecidos permanecem no denominador. Exibir também o tempo excluído do denominador, sem identidade privada. Antes da retenção, indicar expirado em separado e publicar qual recorte foi computável.
- Cobertura por nível = duração da união dos intervalos locais válidos naquele nível ou superior dividida pelo período elegível computável. Zero elegível retorna `null` com motivo. Conteúdo requer extração válida. Ciclo saudável sozinho não comprova cobertura do conteúdo. Separar fonte importada, dias com registro, dias parciais e cobertura combinada. Ditado pontual nunca preenche intervalo de tela.
- Manter a cronologia de apps como fato bruto. Separar uma classificação exclusiva por trecho de primeiro plano e faixas sobrepostas para agentes, som, reunião e janelas. Uma reunião pode coincidir com interação. Usar união, não soma, para o relógio humano. Sem execução comprovada, exibir agente indeterminado.
- Entrada recente do sistema em até 3 s sustenta interação observada. Leitura estática e supervisão requerem contexto ou confirmação e recebem indicação de estimativa. Mudança automática de texto preserva continuidade visual. Sem sinais adicionais, recuar a interação até a última entrada ao atingir o limite configurável, proposto em 5 min para compatibilidade. Som de fundo é pista opcional desligada de início. Uma sessão de microfone isolada, inclusive ditado, não cria reunião. Suspensão requer evento do sistema. Lacunas históricas ambíguas ficam desconhecidas na leitura nova.
- Preservar `focusedMs` e equivalentes legados como tempo de sessão, com versão e descrição de compatibilidade. Publicar `foregroundMs`, `interactionMs`, `estimatedFocusMs`, `agentMs`, `unclassifiedMs` e `coverage`. Cada percentual usa denominador declarado. Um dia sem fonte não vale zero de produtividade.

### 3. Projetos, regras e correções

Para cada trecho, `resolve_attribution(evidence, rules, scope) -> Attribution` retorna objetivo primário, etiquetas, origem, confiança e referências opacas. Prioridade proposta, da maior para a menor, é correção explícita, sessão intencional, regra ordenada, vínculo estável de tarefa ou repositório, raiz do documento, classificação local e sugestão de IA. Conflitos no mesmo nível ficam pendentes. Uma referência direta é verificável, uma heurística é estimada e ausência de suporte é desconhecida. Identificar raiz mais próxima dentro das pastas permitidas por marcadores como `.git`, `Cargo.toml`, `Package.swift`, `package.json`, `pyproject.toml` e `.obsidian`. Separar projetos homônimos por identificador local. Evitar varredura de disco.

Reutilizar `coding_agents/` e conectores autorizados. Adaptadores opcionais entregam `SourceEvent(source, externalRef, projectRef, runRef, kind, at, scope)`. Usar eventos documentados de conversa, comando redigido ou referência, execução, espera, aprovação, resultado e reabertura. Zeron e Aside exigem prova de referência estável em ambiente sintético antes de anunciar suporte. Na ausência dela, expor só o contexto permitido de janela como indício. Nunca alimentar tempo de execução com esse indício. Para GitHub e Linear, associar IDs autorizados. Telegram por conversa exige opção própria e identidade verificável, sem armazenar o corpo. Revogar uma fonte invalida seus derivados. Sem leitura de bancos privados, credenciais ou conversas alheias.

Separar sessão bruta por app e bloco de objetivo. Trocas dentro do mesmo objetivo mantêm o bloco. Interrupção inferior a 120 s sem objetivo concorrente confirmado pode ser exibida dentro dele, descontada da duração. Em 120 s, separar. Troca confirmada de objetivo ou lacuna maior que 300 s separa de imediato. Preservar os registros originais. Sessão manual pode terminar por relógio ou ausência configurável. Propor lembrete após 15 min e término reversível ao início da ausência após 2 h ausente ou 30 min suspenso, apenas quando o recurso estiver ligado. Não há limite de duração de gravação.

Versionar regras, correções e projeções. Prévia lista intervalo, registros, conflitos e variação de totais. Uma revisão transacional atualiza apenas intervalos afetados e marca resumos anteriores como desatualizados, com recálculo determinístico imediato. Gerar nova narrativa paga só pelas regras existentes do provedor. Desfazer registra revisão inversa respeitando exclusões posteriores.

### 4. Relatórios e experiência de uso

- Em Hoje, reutilizar aviso de estado e linha do tempo. Mostrar nível efetivo, última gravação válida de atividade, motivo e ação. Separar abas por aplicativo e objetivo, faixas alinhadas, lista equivalente, seleção de intervalo e caminho de detalhe até a evidência. Corrigir por teclado e desfazer. Mostrar estados vazio, carregando, expirado, parcial, indisponível e erro. Preservar densidade, tokens, claro/escuro, formatos locais, pt-BR e inglês. Sinalizar incerteza com texto além da cor.
- Foco estimado por blocos com papel definido pela pessoa, mínimo inicial de 25 min elegíveis. Metas diárias por etiqueta, tendência e mapa por hora. Medir transições e retornos, separar interrupção de mudança de objetivo. Comparar agenda opcional somente leitura pelo conector existente e, quando autorizado, agenda do sistema disponível. Não persistir descrições. Evento marcado não comprova realização.
- Em `day_intelligence/hour.rs`, fixar primeiro duração com intervalos atribuídos sem sobreposição. Aplicar a normalização existente apenas ao saldo estimável, preservando segundos sem atribuição. Usar modelo somente nas condições atuais. Painéis leem números determinísticos, inclusive sem IA. Manter salvaguardas de privacidade e isolamento para dados usados em prompts.
- Um evento de reabertura exige o mesmo item após conclusão. Falha ou nova tentativa é exibida à parte. Tempo economizado exige referência humana comparável declarada. Mostrar duração de execução, espera, intervenções e taxa de conclusão validada com denominador. Nenhum ranking quando faltarem resultados comparáveis. Meta de qualidade é medir concordância em amostras antes da correção e comparar a versão anterior sobre as mesmas referências, separando abstenções e quantidade avaliada.

### 5. Retenção e memória

SQLCipher guarda estado, fatos minimizados, regras e projeções de atividade. Continuar separando dados da instalação de notas, ditados, memória pessoal e conectores por perfil. Compor por autorização em leitura. Nunca gravar texto privado de perfil numa projeção comum. Manter textos e índices sujeitos à expiração, inclusive trechos de resumos. Uma memória com retenção maior preserva somente fatos estruturados permitidos ou conteúdo explicitamente salvo para esse fim.

| Camada | Política proposta, sujeita à escolha |
| --- | --- |
| Conteúdo bruto | Preservar `retentionDays`, padrão 30 dias |
| Ditados | Por perfil, 7 dias inicialmente, opções de 30 e 90 |
| Atividade estruturada | Herdar prazo vigente, oferecer 12 meses |
| Resumo diário | Herdar prazo vigente, oferecer 24 meses |
| Resumo mensal e memória de projeto | Prazo finito herdado, até exclusão apenas com escolha explícita |

Registrar corte por perfil para evitar ressurreição de dados vencidos. Conferir corte na leitura antes da remoção física. Preservar o cursor de processamento de quadros e limpar em lotes. Ao excluir ou revogar, invalidar imediatamente fatos dependentes, busca, cache, evidências e cursores. Regenerar somente a partir de entradas ainda permitidas. Guardar referência de origem expirada sem conteúdo. Nunca reter cópia de texto excluído como evidência.

### 6. Consultas e interoperabilidade

Relatórios usam intervalo, fuso, revisão, escopo e filtros. `coverage`, `sources`, `limitations`, `complete`, `hasMore` e `nextCursor` acompanham os resultados relevantes. Distinguir completude da consulta e da coleta. Cursor opaco vinculado a revisão, último horário e ID, filtros, cliente, perfil e política. Ordenar por instante e ID por coleção. Usar marca máxima para ignorar novas inserções durante uma leitura. Em mudança incompatível, exigir reinício explícito. Respeitar teto existente de registros e bytes. Preservar `truncated` e formato legado, publicar estatísticas do intervalo uma vez por consumo e paginar detalhes longos. Revalidar permissões a cada chamada. Sem acesso direto ao SQL pelo cliente.

| Ferramenta | Resultado específico |
| --- | --- |
| `get_capture_health` | Estados, motivos e cobertura por origem |
| `get_activity_report` | Totais, sessões e lacunas por período |
| `get_project_history` | Objetivos, entregas, decisões e bloqueios |
| `get_focus_patterns` | Blocos, metas e distribuição horária |
| `get_context_switches` | Trocas de app, objetivo, interrupções e retornos |
| `get_agent_productivity` | Execução, espera, aprovações e resultados por agente |
| `get_rework_analysis` | Reaberturas e repetição com evidência |
| `get_behavior_trends` | Períodos comparáveis, cobertura e limitações |
| `get_activity_evidence` | Origem, tipo de certeza e referência autorizada |

Oferecer `clovy-mcp activity report|events|sessions|tags` pelo mesmo relay, preservando o modo stdio sem subcomando. Filtros `--from`, `--to`, `--app`, `--project`, `--tag` e `--format text|json|csv`. Interrupção ou página inválida devolve saída incompleta explícita e código não zero. Neutralizar fórmulas em CSV. O contrato de `get_activity_report` inclui as quatro vistas.

Para Trace, aceitar por seleção o CSV 0.2.1 com cabeçalho `start,end,seconds,app,bundle_id,title,path,url,tags`. Interpretar aspas, vírgulas, Unicode e datas com deslocamento. Rejeitar fuso ambíguo, intervalo invertido, diferença de duração superior a um segundo e contexto cuja privacidade seja incerta. Confirmar dispositivo manualmente. Comparar interseção por app em segundos com o mesmo relógio, informar divergências sem tratar Trace como verdade absoluta. Propor apenas a diferença elegível após subtrair dados locais, períodos protegidos, remoções e importações anteriores. Gravar lote atômico identificado por dispositivo, origem, intervalo e identidade normalizada. Desfazer por lote. Creditar a fonte externa separadamente.

## Risks / Trade-offs

- [Privacidade com permissões parciais] → bloquear o registro sem comprovação de elegibilidade, explicar a perda de cobertura sem nomear janela privada.
- [Sobrecarga de eventos] → fila limitada, descarte diagnosticado, eventos compactados e OCR fora do caminho de troca. Medir CPU, memória, bytes por hora e atraso no mesmo roteiro antes e depois.
- [Classificação excessiva] → permitir abstenção, comparar evidência humana e preservar medições sem modelo. Não promover automaticamente uma sugestão à categoria confirmada.
- [Dados antigos ou relógio regressivo] → marcar versão, descontinuidades, causa indeterminada e recorte por dispositivo. Nunca reconstituir atenção inexistente.
- [Conflito com outras mudanças] → conferir deltas ao integrar e manter as opções novas desativadas até aceitação específica. Nenhuma dependência de publicação do conjunto Windows em andamento.

## Migration Plan

1. Adicionar versões compatíveis, tabelas e índices com migração atômica e teste de falha. Abrir cópias sintéticas da versão anterior. Antes de mudanças em preferências preservar a unidade completa, preparar restauração e provar alterações pontuais. Nunca repetir `defaultsVersion` nem reativar preferência desligada.
2. Produzir leituras comparativas em perfil isolado. Liberar internamente por etapa, primeiro saúde e níveis, depois tempo, atribuição, retenção, consultas e intercâmbio. Relatórios existentes permanecem legíveis e rotulados como legados. Sem reprocessamento externo automático.
3. Inativar recursos novos por chave de função em caso de regressão e voltar às leituras compatíveis na mesma versão. Reverter migração incompleta por transação. Downgrade de binário só com compatibilidade comprovada em cópia isolada. Não restaurar dados pessoais vencidos ou sobrescrever bases.
4. Usar os testes de aceite de `tasks.md`. Isolar o candidato do trabalho de gravação em andamento. Manter as opções de privacidade e usar somente dados sintéticos nas provas. Executar a suíte completa na árvore candidata, com os ajustes mínimos necessários para a verificação passar. Preservar as garantias de entrega do MCP inclusive quando o serviço for desligado durante uma chamada.
5. Publicar a próxima versão de correção disponível, prevista como v0.1.20, por meio do fluxo release.yml em guivarelaxp/os-clovy. Confirmar a revisão da tag, os dois pacotes, as assinaturas de atualização, os links públicos e o manifesto latest.json. Não substituir uma versão existente nem alterar as configurações de plataforma para contornar uma falha.
