# day-intelligence Specification

## Purpose
Gera, a partir da atividade, das sessões de agentes e das reuniões do Clovy, relatórios por hora, frentes de trabalho e um resumo do dia com standup, entregues no horário e avisados por notificação.

## Requirements

### Requirement: Destilação local antes do modelo
Antes de qualquer chamada de modelo, o texto capturado de cada sessão SHALL passar por uma destilação local que remove interface repetida e lixo, deduplica trechos lexical e semanticamente (com embeddings calculados localmente), seleciona trechos representativos e preserva entidades (identificadores de tickets, hashes, números de PR, caminhos de arquivo). A destilação MUST não usar rede, exceto para baixar o modelo de embeddings uma única vez.

#### Scenario: Entidades preservadas
- **WHEN** a sessão contém linhas repetidas de interface e uma linha com `KAN-123` e um caminho de arquivo
- **THEN** o texto destilado não contém as linhas repetidas e contém `KAN-123` e o caminho
- Test: unit — pipeline de destilação com texto sintético

### Requirement: Relatório por hora
Para cada hora concluída com atividade e provedor habilitado o sistema SHALL fazer uma única chamada para narrativa e proporções. O Clovy MUST atribuir primeiro os segundos sustentados por evidências e distribuir somente o saldo estimável por pesos, marcando estimativas. O restante MUST ficar sem atribuição. A soma MUST fechar com os segundos da sessão. Frações positivas abaixo de um minuto MUST aparecer como "< 1 min".

#### Scenario: Minutos normalizados
- **WHEN** a hora teve 42 min de sessão estimáveis sem atribuição direta e o modelo estima 30 e 30 min para duas atividades
- **THEN** o relatório mostra 21 e 21 min
- Test: unit — normalização de tempos

#### Scenario: Hora curta com várias atividades
- **WHEN** a hora teve 2 min estimáveis sem atribuição direta e o modelo lista três atividades com pesos 10, 1 e 1
- **THEN** as três recebem tempo maior que zero, a soma é 2 min e as menores aparecem como "< 1 min"
- Test: unit — normalização de tempos; component — cartão da frente com atividade abaixo de um minuto

#### Scenario: Peso zero do modelo
- **WHEN** há saldo estimável suficiente e o modelo lista uma atividade com peso zero ou inválido
- **THEN** a atividade ainda recebe tempo maior que zero e a soma continua igual ao tempo medido
- Test: unit — normalização de tempos

#### Scenario: Relatório gravado antes da mudança
- **WHEN** a frente inclui um relatório antigo com minutos inteiros
- **THEN** esses minutos entram na soma da frente sem erro
- Test: unit — leitura das frentes com relatório antigo

#### Scenario: Evidência tem precedência
- **WHEN** existem 30 minutos confirmados de A e 12 estimáveis entre B e C com pesos iguais
- **THEN** A fica com 30 minutos observados e B e C recebem seis minutos estimados cada, sem alterar a medição humana
- Test: unit — rateio por segundos e saldo sem hipótese

### Requirement: Frentes de trabalho do dia
O sistema SHALL agrupar os relatórios por hora em frentes de trabalho do dia, incorporando cada novo relatório às frentes existentes (atribuindo a uma frente ou criando outra) sem reescrever frentes já registradas.

#### Scenario: Hora atribuída a frente existente
- **WHEN** existe a frente "Corrigir bug de login" e a nova hora continua esse trabalho
- **THEN** a hora é anexada a essa frente e as demais frentes não mudam
- Test: unit — dobra incremental com resposta de modelo simulada

### Requirement: Resumo do dia e standup
O sistema SHALL gerar o resumo do dia com narrativa, insights, standup (feito, em andamento, bloqueios) e painéis gráficos, incluindo as reuniões e notas gravadas no Clovy naquele dia e os blocos de agentes de código. Números exibidos nos painéis MUST vir dos dados gravados no momento da exibição, não do texto do modelo. O texto MUST seguir o idioma da interface; as chaves do JSON trocado com o modelo MUST permanecer em inglês.

#### Scenario: Resumo em português
- **WHEN** a interface está em pt-BR e o resumo do dia é gerado
- **THEN** narrativa e standup aparecem em português e os totais dos painéis batem com as estatísticas do dia
- Test: integration — geração com provedor falso e conferência dos totais

#### Scenario: Reunião incluída
- **WHEN** o usuário gravou uma reunião no Clovy às 15:00
- **THEN** o resumo do dia menciona a reunião pelo título da nota
- Test: integration — montagem do contexto do resumo com nota de reunião de teste

### Requirement: Agendamento com recuperação
O resumo do dia SHALL ser gerado automaticamente uma vez por dia no horário configurado (padrão 18:00) e, se o Mac estava suspenso nesse horário, ao acordar. O usuário MUST poder gerar novamente sob demanda. Sem provedor de atividade, o agendamento MUST ficar inativo.

#### Scenario: Mac dormindo às 18:00
- **WHEN** o Mac dorme das 17:30 às 19:00
- **THEN** o resumo é gerado logo após acordar e apenas uma vez naquele dia
- Test: unit — agendador com relógio simulado

### Requirement: Notificações
O sistema SHALL notificar quando o resumo do dia estiver pronto e quando houver falha do sistema de atividade, com ação para abrir a vista correspondente e, quando a plataforma permitir ações, "Adiar 1h". Notificações MUST respeitar o horário silencioso configurado e a chave geral de notificações.

#### Scenario: Horário silencioso
- **WHEN** o horário silencioso é 22:00–08:00 e o resumo fica pronto às 23:00
- **THEN** a notificação só é entregue às 08:00
- Test: unit — política de entrega com relógio simulado

#### Scenario: Abrir pela notificação
- **WHEN** o usuário clica na notificação de resumo pronto
- **THEN** o Clovy abre a vista "Hoje" no resumo daquele dia
- Test: e2e — app de desenvolvimento, notificação real e captura da vista aberta

### Requirement: Vista do resumo
A vista "Hoje" SHALL exibir o resumo do dia, as frentes de trabalho e os relatórios por hora, com cópia do standup em um clique e estado claro quando o recurso estiver desligado por falta de provedor.

#### Scenario: Copiar standup
- **WHEN** o usuário clica em "Copiar standup"
- **THEN** o texto do standup vai para o clipboard formatado em tópicos
- Test: unit — componente do resumo com dados de teste

### Requirement: Tempo das frentes sem zero
O tempo de cada frente e o total "ativos" da grade SHALL ser a soma dos tempos das suas atividades. Uma frente com tempo positivo abaixo de um minuto MUST aparecer como "< 1 min", nunca como "0 min".

#### Scenario: Frente de poucos segundos
- **WHEN** uma frente recebe só 40 segundos de uma hora
- **THEN** o cartão mostra "< 1 min" e o total da grade inclui os 40 segundos
- Test: component — grade de frentes com frente de 40 segundos

### Requirement: Indicadores de concentração e metas
A pessoa SHALL definir metas mínimas ou máximas por etiqueta, marcar atividades como foco, neutras ou distrações e consultar duração, maior bloco, interrupções, origem e retornos por hora. Um bloco de foco estimado MUST exigir 25 minutos elegíveis por padrão, descontar interrupções e permanecer distinto da mera permanência em um aplicativo.

#### Scenario: Alternância no mesmo projeto
- **WHEN** duas trocas de app sustentam o mesmo objetivo em um bloco com 25 minutos elegíveis e um minuto pessoal
- **THEN** o relatório contabiliza 25 minutos na meta, distingue trocas de interrupções e explica a exclusão do minuto pessoal
- Test: unit — limites de 24 e 25 minutos e sessão simultânea

### Requirement: Agenda e tendências verificáveis
Com acesso opcional à agenda, o usuário SHALL comparar planejado e observado no mesmo fuso, inspecionar um evento e comparar dias, semanas, meses e anos com cobertura. O relatório MUST distinguir compromisso marcado de participação confirmada, informar lacunas e evitar extrapolar para horas de sono, atenção ou tempo economizado.

#### Scenario: Reunião agendada durante indisponibilidade
- **WHEN** o calendário contém um evento sem confirmação e a coleta falhou nesse intervalo
- **THEN** o evento fica apenas no planejado, o comparativo marca cobertura parcial e a agenda pode ser desconectada
- Test: integration — calendário simulado, sobreposição, cancelamento e horário de verão

### Requirement: Resultados e precisão das estimativas
Relatórios SHALL apresentar por projeto o volume confirmado de entregas, reaberturas, bloqueios, tempo humano observado e execução de agentes, com origem e denominador. MUST permitir validar uma amostra e ver concordância anterior à correção, itens corrigidos e proporção sem classificação. Totais e cobertura MUST funcionar sem provedor de IA.

#### Scenario: Calibração com referências
- **WHEN** 16 entre 20 atribuições avaliadas estão corretas antes de editar e cinco outras não têm avaliação
- **THEN** a interface mostra 16 de 20, separa os cinco pendentes e mantém o resultado anterior após as correções
- Test: integration — amostra versionada, sem provedor e sem rótulos suficientes
