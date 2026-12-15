# Spec Delta

## MODIFIED Requirements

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

## ADDED Requirements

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
