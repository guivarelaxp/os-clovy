# Proposal

## Why

Hoje uma atualização automática pode contar como foco, a falta de captura pode parecer ausência e o agente pode receber apenas parte do período pedido. Quem alterna entre navegador, editor e agentes precisa distinguir o tempo observado, o trabalho em paralelo e as conclusões que ainda dependem de confirmação.

## What Changes

- Avisar quando a coleta falhar, explicar as lacunas e permitir continuidade básica opcional com as permissões disponíveis. Preservar pausas, exclusões, escolhas anteriores e isolamento de dados.
- Registrar trocas imediatas e contexto simultâneo. Medir separadamente interação, leitura provável, supervisão, reuniões e execução de agentes.
- Reunir sessões por objetivo, reconhecer projetos e permitir corrigir intervalos e aplicar regras reversíveis ao histórico.
- Ampliar Hoje com faixas paralelas, inspeção de evidências, metas, tendências e comparação com calendário. Oferecer memória longitudinal com prazos escolhidos pelo usuário.
- Disponibilizar relatórios completos e verificáveis em consultas MCP paginadas e em linha de comando. Permitir comparar e complementar o histórico com uma exportação selecionada do Trace, mediante confirmação.
- Entregar em etapas úteis por si mesmas. A primeira permite saber se os dados do dia são confiáveis mesmo sem integrações ou IA.

## Capabilities

### New Capabilities

- `activity-attribution` — projetos, fontes autorizadas, regras, correções e agrupamento por objetivo.
- `activity-history` — retenção por camada, memória de projetos e proveniência.
- `activity-exchange` — comparação com Trace, importação reversível e exportação por CLI.

### Modified Capabilities

- `activity-capture` — permissões por nível, saúde, eventos e sinais simultâneos.
- `activity-timeline` — lacunas, presença, categorias, totais e visualização das faixas.
- `day-intelligence` — tempo por evidência, metas, calendário, relatórios e avaliação.
- `dictation` — retenção configurável e uniforme entre consumidores.
- `clovy-mcp-server` — paginação consistente e novas consultas de leitura com cobertura.

## Impact

Afeta o núcleo Rust do Clovy, adaptadores macOS e Windows, SQLite de atividade com SQLCipher, repositório de ditados, interface React, relatórios e relay local. Mudanças aditivas com leitura de formatos antigos e novos cálculos identificados por versão. A análise se baseia no Clovy 0.1.19 e em comportamentos públicos do Trace. O plano preserva as mudanças abertas de inicialização, apresentação e gravação no Windows. Inclui a publicação do Clovy no GitHub Releases para macOS e Windows após a aprovação dos testes. Ficam de fora a instalação pessoal, o acesso ao histórico pessoal, a ativação de fontes e a substituição das configurações do usuário.
