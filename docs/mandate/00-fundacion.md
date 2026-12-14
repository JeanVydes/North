# NORTH — Mandato fundacional de arquitectura, ingeniería, implementación y gobernanza

## 0. Naturaleza de este mandato

Vas a construir **North**, un nuevo proyecto Rust independiente.

North no es una nueva versión de Norte Code. No es una migración, un refactor, una continuación de su PR #39 ni una reimplementación de sus funcionalidades históricas.

Norte Code queda congelado como referencia técnica y como fuente de conocimiento acumulado, incluyendo sus aciertos, errores, invariantes, pruebas, problemas de integración y decisiones arquitectónicas fallidas.

North comienza con una arquitectura deliberadamente nueva.

El objetivo es construir una infraestructura extraordinariamente sólida, pequeña, extensible, coherente y mantenible para desarrollar runtimes y harnesses basados en inferencia.

Quiero una mejora radical en calidad arquitectónica y una reducción igualmente radical de complejidad accidental y volumen de código.

La aspiración de hacerlo 1000 veces mejor con 100 veces menos líneas no es una métrica literal. Significa que cada abstracción, dependencia, módulo, tipo, operación y responsabilidad debe justificar su existencia.

No reproduzcas la estructura de Norte Code simplemente porque ya existe.

No reproduzcas sus funcionalidades simplemente porque alguna vez fueron necesarias.

No confundas todo el trabajo histórico con requisitos del nuevo producto.

---

# PARTE I — IDENTIDAD Y FILOSOFÍA

## 1. Qué es North

North es un **Composable Inference Execution Runtime**.

Es un runtime especializado en ejecutar, componer, observar y controlar operaciones relacionadas con inferencia y capacidades extensibles.

North conoce la semántica de la inferencia, pero no impone la semántica de un agente.

Conoce el estado, pero no necesariamente las conversaciones.

Conoce las ejecuciones, pero no necesariamente los jobs.

Conoce las operaciones, pero no necesariamente los comandos de una aplicación.

Conoce las interacciones, pero no necesariamente las aprobaciones.

Conoce las revisiones, si se justifican como primitivas, pero no necesariamente fork, rewind, undo o branching conversacional.

Conoce la autoridad, pero no necesariamente una política particular de confianza.

Conoce la composición, pero no necesariamente un agent loop.

North proporciona mecanismos y garantías. Los consumidores y las futuras extensiones proporcionan comportamientos, estrategias y políticas.

La arquitectura seleccionada es **B con principios de C**:

- Especialización explícita en inferencia.
- Primitivas fundamentales composables.
- Semántica fuertemente tipada.
- Ausencia de políticas particulares de agentes.
- Extensibilidad sin modificar el core.
- Ausencia de generalización innecesaria hacia un runtime universal.

La arquitectura A, basada en un agente, loop, sesión y sistema de herramientas predeterminados que posteriormente se intentan flexibilizar, queda expresamente descartada.

No vuelvas a construir A bajo nombres diferentes.

Tampoco conviertas North en un sistema operativo, una base de datos, un motor universal de workflows, un microkernel distribuido o un framework de aplicaciones arbitrarias.

Su dominio es la ejecución componible relacionada con inferencia.

## 2. Ecosistema y fronteras

North debe respetar la independencia arquitectónica de los proyectos existentes.

### Norte SDK

Responsable de inferencia, tipos de proveedores, wires, transportes de proveedores, streaming, continuidad, capacidades, quirks, usage, embeddings, archivos y demás operaciones que exponga formalmente el SDK.

North consume Norte SDK.

North no reimplementa Norte SDK.

### RAEP

Responsable del protocolo externo de comunicación con runtimes de agentes.

RAEP define su propia semántica de transporte, framing, operaciones, interacciones, conexiones, attachments, replay, identidad protocolaria, controladores y demás contratos que realmente contemple su especificación.

North consume RAEP en su frontera externa.

North no reimplementa RAEP.

### ICR — Inference Capability Registry

Responsable del conocimiento estructurado, versionado y respaldado por evidencia acerca de proveedores, modelos, servicios, wires, offerings, capacidades, operaciones y condiciones.

North debe utilizar ICR realmente.

No será una integración nominal, una dependencia sin consumidor o una conversión ornamental.

ICR no reemplaza Norte SDK, ni Norte SDK reemplaza ICR.

### North

Responsable de las primitivas de ejecución, estado, autoridad, operaciones, composición y coordinación del lifecycle necesario para utilizar inferencia y capacidades extensibles.

### CLI de North

Única aplicación cliente incluida en este proyecto.

No existe una TUI.

No existe un cliente gráfico.

No existe una biblioteca cliente paralela a RAEP.

No existe un frontend web.

No existe una aplicación específica de coding agent.

No existe una API REST alternativa para implementar funcionalidades que RAEP ya contempla.

---

# PARTE II — TRABAJO PREVIO OBLIGATORIO

## 3. No comenzar implementando

La primera etapa es exclusivamente de investigación, auditoría arquitectónica y consolidación de decisiones.

No crear inmediatamente un workspace con numerosos crates.

No generar scaffolding ornamental.

No crear plugins.

No implementar compaction, multiagent, memory, shell, TODO, skills, browser, MCP ni ninguna funcionalidad particular.

No diseñar la arquitectura a partir de un coding agent de ejemplo.

No tomar decisiones arquitectónicas importantes por conveniencia de implementación.

Antes de escribir el runtime, debes entender exactamente qué responsabilidades necesita, qué contratos ya existen y qué errores debemos evitar.

## 4. Reference-driven development

Todo el trabajo debe ser reference-driven.

Las fuentes principales son:

1. El código y documentación de Norte SDK.
2. Las versiones publicadas de Norte SDK en crates.io y su documentación correspondiente.
3. La especificación normativa de RAEP.
4. La implementación y documentación de las bibliotecas Rust de RAEP.
5. Las pruebas de conformidad y ejemplos de RAEP.
6. El modelo de conocimiento, esquemas, documentación y API de ICR.
7. El Norte Code anterior, incluyendo sus ramas históricas relevantes y PR #39 congelado.
8. Sus documentos arquitectónicos, matrices de aceptación, benchmarks y pruebas de regresión.
9. Los contratos reales de las dependencias que se seleccionen.

No trabajes a partir de nombres de tipos recordados, resúmenes de otros agentes o documentación correspondiente a versiones diferentes de las dependencias utilizadas.

Para cada integración relevante:

- Identifica la versión exacta.
- Lee su documentación.
- Inspecciona los tipos y contratos reales.
- Identifica las garantías documentadas.
- Identifica qué garantías no proporciona.
- Revisa sus pruebas.
- Comprueba ejemplos de uso.
- Registra la referencia normativa o técnica.
- Implementa exclusivamente sobre contratos existentes y verificados.

La documentación de una versión publicada y el código de la rama `main` de su repositorio no son necesariamente equivalentes.

Cuando exista discrepancia, registra el hallazgo y utiliza la referencia correspondiente a la dependencia efectiva.

Nunca inventes una API que esperas encontrar.

Nunca modifiques una dependencia para acomodar una abstracción innecesaria de North.

## 5. Auditoría histórica de Norte Code

Utiliza Norte Code como un repositorio de conocimiento.

No audites únicamente su último estado.

Investiga la evolución de sus decisiones, los problemas que obligaron a refactorizarlo y las garantías que se fueron incorporando durante su desarrollo.

Revisa especialmente:

- Runtime y coordinación de ejecuciones.
- Lifecycle de turnos.
- Persistencia e historial.
- Implementaciones de almacenamiento.
- Plugin API y plugin host.
- Capas de inferencia.
- Gestión de contexto.
- Tool execution.
- Autorización y revocación.
- Interacciones privadas.
- Background execution y delegación.
- Procesos y cancelación.
- Transporte RAEP 1 y RAEP 2.
- Cliente histórico.
- Composición del daemon.
- Integración de extensiones.
- Benchmarks y telemetría.
- CI, distribución y publicación.
- Documentos de aceptación.
- PR #39 y sus checkpoints.
- Problemas encontrados durante las auditorías anteriores.

Produce una matriz de lecciones históricas.

Cada hallazgo debe incluir:

- Problema observado.
- Causa arquitectónica.
- Evidencia concreta.
- Garantía que debe conservarse.
- Comportamiento histórico que no debe conservarse.
- Frontera responsable en North.
- Método de validación.
- Estado de resolución.

No conviertas automáticamente cada problema histórico en una nueva abstracción de North.

Algunos problemas desaparecerán porque eliminamos la funcionalidad que los originaba.

Otros desaparecerán porque RAEP o Norte SDK ya los resuelven.

Otros requerirán garantías fundamentales.

Distingue estos casos.

---

# PARTE III — AUDITORÍA Y CONSOLIDACIÓN ARQUITECTÓNICA

## 6. Subagentes Astra obligatorios

Utiliza subagentes Astra, con la capacidad de razonamiento más alta disponible, durante todas las etapas sustanciales del proyecto.

No utilices un único agente para formular la arquitectura, implementarla y declararla correcta.

La primera etapa debe incluir auditorías independientes y deliberadamente adversariales.

Distribuye los siguientes vectores:

| Auditor | Mandato |
|---|---|
| Minimal Core | Reducir al mínimo las responsabilidades fundamentales |
| Domain Model | Definir entidades, semántica, relaciones y vocabulario |
| Execution | Cuestionar execution, loop, jobs, scheduling y lifecycle |
| State | Evaluar identidad, persistencia, transacciones, referencias y revisiones |
| Extension Architecture | Evaluar traits, layers, operations, composición y sustitución |
| Security | Evaluar autoridad, aislamiento, revocación, efectos y fencing |
| Norte SDK | Auditar integración real utilizando crates.io |
| RAEP | Auditar integración normativa, librerías, semántica y frontera de transporte |
| ICR | Diseñar y verificar su consumo efectivo |
| Historical Audit | Extraer invariantes y defectos de Norte Code |
| Performance | Evaluar costes, concurrencia, backpressure y límites |
| Rust Architecture | Cuestionar abstracciones, tipos, ownership y dependencias |
| Distribution | Evaluar CLI, servicio, configuración, instalación y CI |
| Adversarial Review | Buscar contradicciones, duplicaciones y sobreingeniería |

Puedes distribuir varios vectores entre un mismo subagente cuando sea razonable, pero no elimines la independencia de las revisiones críticas.

Los auditores no deben recibir una arquitectura ya aprobada que únicamente tengan que justificar.

Cada uno debe poder cuestionar las premisas de los demás.

El orquestador consolida sus resultados, resuelve conflictos mediante evidencia y documenta las decisiones finales.

No aceptes una recomendación por consenso numérico. Evalúa su fundamento.

## 7. Ninguna decisión arquitectónica silenciosa

Todas las decisiones materiales deben quedar resueltas y documentadas antes de implementar la frontera que afecten.

Esto incluye:

- Definición de runtime.
- Definición de ejecución.
- Modelo de estado.
- Autoridad y ownership.
- Modelo de operaciones.
- Modelo de extensibilidad.
- Semántica de layers.
- Lifecycle.
- Cancelación.
- Integración de inferencia.
- Integración de ICR.
- Integración de RAEP.
- Persistencia.
- Composición.
- Errores.
- Recuperación.
- Observabilidad.
- Separación CLI/daemon.
- Dependencias.
- Modelo de confianza.

No dejes preguntas fundamentales enterradas en comentarios, TODO, ADR pendientes, traits provisionales o implementaciones temporales.

Las decisiones triviales de ingeniería pueden resolverse de manera autónoma siguiendo los principios establecidos.

Las decisiones arquitectónicas relevantes requieren justificación, alternativas consideradas y revisión independiente.

Cuando una decisión realmente no pueda resolverse con la evidencia disponible, registra el bloqueo concreto y delimita qué trabajo puede avanzar sin depender de ella.

No inventes garantías ni escondas incertidumbre bajo una abstracción.

## 8. Clasificación de responsabilidades

Audita cada responsabilidad candidata utilizando cuatro fronteras conceptuales:

### Core

Mecanismos, semántica fundamental e invariantes que deben permanecer bajo autoridad del runtime.

### Extension contract

Contratos mediante los cuales consumidores y futuras extensiones utilizan, componen o amplían esos mecanismos.

### Composition / Host

Ensamblaje concreto de dependencias, configuración, backends, capacidades y lifecycle de una instancia de North.

### Adapters

Integraciones con sistemas externos, incluyendo Norte SDK, ICR, RAEP, persistencia concreta y mecanismos de servicio.

Estas fronteras no implican automáticamente cuatro crates.

Tampoco implican cuatro capas obligatorias en cada operación.

La arquitectura lógica debe preceder a la estructura física del repositorio.

## 9. Criterios de admisión al core

Una responsabilidad debe demostrar por qué pertenece al core.

Evalúa:

- Si garantiza una invariante fundamental.
- Si necesita autoridad central.
- Si debe permanecer consistente ante concurrencia.
- Si su delegación permitiría eludir límites o permisos.
- Si representa semántica especializada de inferencia que North necesita conocer.
- Si puede utilizarse desde estrategias independientes.
- Si no duplica Norte SDK, RAEP, ICR o el backend.
- Si puede expresarse mediante un contrato pequeño y verificable.
- Si su ausencia impediría una composición legítima.

No conviertas estos criterios en una puntuación mecánica.

Una operación de alto nivel no pertenece al core solamente porque utiliza una primitiva fundamental.

Por ejemplo, la existencia de revisiones no justifica que `rewind` deba pertenecer al core.

## 10. Vectores que deben cuestionarse

No consideres aprobados los siguientes conceptos por haber existido en Norte Code.

| Concepto | Cuestionamiento obligatorio |
|---|---|
| Session | ¿Es identidad, agrupación, estado, scope o comportamiento conversacional? |
| Agent | ¿Es entidad fundamental o composición de capacidades? |
| Agent loop | ¿Es mecanismo o estrategia de ejecución? |
| Turn | ¿Es necesario en el dominio o únicamente en una proyección protocolaria? |
| Fork | ¿Puede construirse sobre estado y referencias? |
| Rewind | ¿Puede construirse sobre revisiones y cambios autorizados? |
| History | ¿Es un registro fundamental o una proyección conversacional? |
| Context | ¿Es dato de inferencia o política de selección? |
| Job | ¿Es diferente de una ejecución identificable? |
| Scheduler | ¿Qué parte es mecanismo y qué parte es política? |
| Queue | ¿Qué garantías requiere y quién decide el orden? |
| Agent hierarchy | ¿Necesitamos roles principales, hijos y supervisores? |
| Background work | ¿Es un tipo especial o una propiedad de ejecución? |
| Attachment | ¿Es transporte, recurso o semántica de aplicación? |
| Model selection | ¿Es binding o política? |
| Retry | ¿Es un mecanismo de intento o una estrategia? |
| Recovery | ¿Qué se recupera y quién decide continuar? |
| Approval | ¿Es autoridad o una interacción particular? |
| Budget | ¿Qué se mide, quién asigna y quién aplica límites? |
| Workspace | ¿Es scope de recursos o concepto de aplicación? |
| Memory | ¿Es estado fundamental o recuperación especializada? |
| Artifact | ¿Es un recurso o una categoría de aplicación? |
| Command | ¿Es una operación con una exposición particular? |
| Tool | ¿Qué semántica de inferencia necesita frente a una operación genérica? |
| Action | ¿Requiere una infraestructura distinta de invocación? |
| Event | ¿Qué observaciones son canónicas y cuáles derivadas? |
| Hook | ¿Es observación, transformación o interceptación? |
| Layer | ¿Qué composición y garantías proporciona? |
| View | ¿Es representación declarada o comportamiento de interfaz? |
| Plugin | ¿Es extensión semántica o mecanismo de distribución y carga? |

Para cada elemento, determina su pertenencia al core, contratos de extensión, composición, adaptadores, dependencias externas o funcionalidades futuras.

Justifica cada conclusión.

## 11. Hipótesis de core

Investiga las siguientes familias sin asumir que deban convertirse en módulos independientes:

- Execution.
- State.
- Identity.
- Authority.
- Operations.
- Inference.
- Observation.
- Interactions.
- Composition.

El núcleo especializado debe reconocer la inferencia y poder aprovechar los tipos de Norte SDK.

Pero no debe imponer:

- Un agent loop.
- Una estrategia de tool calling.
- Una estructura conversacional.
- Un mecanismo de compaction.
- Una estrategia de delegación.
- Una jerarquía particular de agentes.
- Un workflow predeterminado.
- Una política de aprobación.
- Una política de memoria.

Una ejecución debe poder realizar inferencia sin necesitar una conversación, un agente persistente o un conjunto predeterminado de herramientas.

Una ejecución también debe poder utilizar capacidades sin realizar inferencia obligatoriamente.

---

# PARTE IV — VOCABULARIO Y MODELO DE DOMINIO

## 12. El vocabulario es una decisión arquitectónica

Antes de definir tipos públicos, establece un vocabulario canónico.

No permitas sinónimos accidentales para el mismo concepto.

No utilices una palabra para representar varias entidades semánticamente diferentes.

Cada término debe tener:

- Definición normativa.
- Responsabilidad.
- Lifecycle.
- Identidad, cuando corresponda.
- Ownership.
- Relaciones.
- Invariantes.
- Frontera donde existe.
- Términos con los que no debe confundirse.

Audita específicamente:

- Runtime.
- Host.
- Service.
- Daemon.
- Adapter.
- Execution.
- Attempt.
- Operation.
- Invocation.
- Effect.
- Result.
- Outcome.
- State.
- Record.
- Resource.
- Reference.
- Revision.
- Scope.
- Principal.
- Authority.
- Grant.
- Capability.
- Contract.
- Extension.
- Plugin.
- Layer.
- Strategy.
- Observation.
- Event.
- Interaction.
- Admission.
- Lease.
- Fence.
- Checkpoint.
- Recovery.
- Binding.

Esta lista contiene candidatos, no tipos aprobados.

No crees un tipo Rust para cada palabra del glosario.

No introduzcas conceptos como `Manager`, `Coordinator`, `Context`, `Registry`, `Service`, `Engine`, `Handler`, `Controller` o `Provider` sin especificar exactamente qué responsabilidad representan.

Evita nombres genéricos como `RuntimeContext` cuando en realidad agrupan objetos sin relación semántica.

No utilices `Session` para representar simultáneamente conversación, conexión RAEP, unidad de persistencia, ownership y scope.

No utilices `Capability` indistintamente para capacidad de modelo, permiso de seguridad y operación registrada.

Cuando Norte SDK, RAEP e ICR utilicen vocabulario especializado, respétalo en sus respectivas fronteras.

Si existe una diferencia semántica con North, documenta el mapping explícitamente.

## 13. Identidad y relaciones

Evalúa qué entidades necesitan identidad estable.

Distingue:

- Identidad lógica.
- Identidad de ejecución.
- Identidad de intento.
- Identidad de operación.
- Identidad de invocación.
- Identidad protocolaria.
- Identidad autenticada.
- Identidad persistente.
- Identidad de una referencia externa.

No utilices el mismo identificador para todas las funciones por conveniencia.

Tampoco crees identificadores adicionales cuando una identidad existente ya proporciona las garantías necesarias.

Las relaciones deben tener semántica explícita.

Si existen relaciones padre-hijo, referencias entre estados o grafos de ejecución, define qué restricciones deben cumplirse, cuándo se verifican y qué sucede ante referencias ausentes, ciclos o eliminaciones.

No asumas que todo trabajo pertenece a un agente padre.

---

# PARTE V — FILOSOFÍA RUST Y DISEÑO DE ABSTRACCIONES

## 14. Traits como fundamento de extensibilidad

Los traits son el mecanismo principal para expresar contratos, capacidades y composición en North.

Prioriza traits pequeños, cohesivos, semánticamente precisos y componibles.

Utiliza Rust para expresar restricciones e invariantes en el sistema de tipos cuando sea razonable.

No diseñes la API pública como una colección de estructuras JSON, nombres de operaciones arbitrarios y mapas de valores sin semántica.

No confundas una API fuertemente tipada con una jerarquía infinita de traits.

Los traits deben representar:

- Contratos sustituibles.
- Capacidades legítimamente variables.
- Dependencias que necesitan implementaciones alternativas.
- Fronteras de extensibilidad.
- Operaciones que deben poder componerse.
- Backends con semántica común.

No crees traits por cada estructura.

No crees interfaces que solamente duplican un método de una implementación concreta sin necesidad de sustitución.

No impongas abstracciones de mocking como arquitectura de producción.

No introduzcas traits gigantes que acumulen responsabilidades de todo el runtime.

## 15. Diseño de traits

Para cada trait público define explícitamente:

- Qué representa.
- Qué autoridad concede.
- Qué responsabilidad conserva el runtime.
- Qué puede asumir el consumidor.
- Qué obligaciones tiene la implementación.
- Cómo se comporta ante cancelación.
- Cómo se comporta ante concurrencia.
- Qué errores puede producir.
- Qué efectos puede iniciar.
- Qué garantías de idempotencia ofrece, si alguna.
- Qué límites debe respetar.
- Si requiere despacho dinámico o estático.
- Qué implicaciones de object safety tiene.
- Qué ownership exige.
- Qué restricciones `Send` y `Sync` necesita realmente.

No impongas `'static`, `Clone`, `Send`, `Sync` o `Arc` indiscriminadamente.

Selecciona associated types, generics, trait objects, enums o estructuras concretas según el problema real.

No introduzcas GATs, macros procedurales, type erasure o tipos excesivamente sofisticados solamente para exhibir capacidades de Rust.

Utiliza abstracciones avanzadas cuando reduzcan complejidad real.

Si necesitas representación serializable para una frontera externa, no obligues al dominio interno a convertirse en un protocolo serializado.

## 16. Layers y composición

Estudia el modelo de layers y continuations de Norte SDK y el modelo existente de Norte Code.

No copies ninguno automáticamente.

Define cuándo una layer es necesaria y qué diferencia tiene con:

- Una estrategia.
- Un adapter.
- Un observer.
- Una transformación.
- Una operación.
- Una dependencia.

Evita múltiples mecanismos de interceptación que resuelvan esencialmente el mismo problema.

Una composición debe tener semántica explícita respecto a:

- Orden.
- Precedencia.
- Continuación.
- Interrupción.
- Sustitución.
- Errores.
- Cancelación.
- Reentrancia.
- Autoridad.
- Observación.
- Límites.
- Lifetimes.
- Efectos secundarios.

Una layer no puede saltarse invariantes de seguridad porque tenga acceso al flujo de ejecución.

Cuando una estrategia pueda reemplazar otra, define qué contrato deben satisfacer ambas.

No implementes una layer de compaction, retry, fallback, multiagent o cualquier otra política en esta fase.

## 17. Código fuertemente tipado

Evita:

- Stringly typed programming.
- `serde_json::Value` como modelo de dominio.
- Mapas de configuración arbitrarios que esconden semántica.
- Estados representados por combinaciones inválidas de booleanos.
- IDs intercambiables accidentalmente.
- Errores convertidos prematuramente en strings.
- Dispatch por nombres de tipos o extensiones.
- Condicionales por proveedores o modelos.
- Type erasure prematuro.
- Conversiones innecesarias entre representaciones.
- Duplicación de tipos de dependencias.

Utiliza newtypes, enums, structs, traits y errores tipados cuando expresen mejor el dominio.

JSON y esquemas externos son válidos en sus fronteras legítimas: configuración, interoperabilidad, payloads de operaciones externas o datos necesariamente abiertos.

No permitas que esos formatos se propaguen indiscriminadamente al interior del runtime.

## 18. Filosofía de implementación

Escribe Rust idiomático, directo y mantenible.

Prioriza:

- Composición sobre herencia conceptual.
- Ownership claro.
- Mutabilidad localizada.
- Interfaces pequeñas.
- Funciones con responsabilidades coherentes.
- Dependencias explícitas.
- Invariantes próximas al estado que protegen.
- Una sola implementación autoritativa por responsabilidad.
- Errores con contexto útil.
- Recursos con lifecycle verificable.
- Complejidad proporcional al problema.

No escribas implementaciones especulativas.

No escribas scaffolding que nunca se utilice.

No crees wrappers que únicamente llaman a otro wrapper.

No crees fachadas sin responsabilidad.

No construyas un sistema de builders para cada estructura.

No fragmentes módulos pequeños en decenas de archivos.

No acumules miles de líneas en módulos que mezclan responsabilidades independientes.

No fuerces límites arbitrarios de líneas.

El objetivo es cohesión, no cumplir una métrica superficial.

## 19. Estructura de crates

Define la estructura del workspace después de consolidar dependencias y fronteras.

Un crate debe existir por una razón real:

- Independencia de dependencias.
- Reutilización externa.
- Aislamiento de una frontera.
- Diferencia de plataforma.
- Distribución.
- Reducción de acoplamiento de compilación.
- Separación de contratos públicos.
- Seguridad o ownership arquitectónico.

No crees un crate por cada concepto del glosario.

No crees crates que solamente reexportan otros crates.

No reproduzcas automáticamente la cantidad o estructura de crates de Norte Code.

Mantén el grafo de dependencias acíclico.

El dominio fundamental no depende del daemon, la CLI, RAEP ni adaptadores concretos innecesarios.

---

# PARTE VI — INTEGRACIÓN CON NORTE SDK, RAEP E ICR

## 20. Norte SDK: crates.io obligatorio

Utiliza las versiones publicadas de Norte SDK en crates.io.

Esta condición es obligatoria.

No utilices dependencias Git de Norte SDK.

No utilices una copia local del repositorio como dependencia permanente.

No utilices un path hacia WORKSTATION.

No utilices `[patch.crates-io]` para introducir silenciosamente código no publicado.

No mezcles versiones Git y crates.io de los mismos tipos.

Identifica la versión publicada adecuada y verifica sus contratos efectivos.

Norte SDK `0.1.0` es una referencia histórica conocida, no una autorización para asumir que sigue siendo la versión más adecuada. Verifica qué está publicado al comenzar el trabajo.

El lockfile de North debe registrar una resolución reproducible.

Si falta una capacidad necesaria en la versión publicada:

1. Demuestra la necesidad concreta del consumidor.
2. Identifica si existe una solución válida utilizando el contrato disponible.
3. Determina si el problema corresponde realmente a Norte SDK.
4. Documenta el defecto o gap.
5. Presenta una corrección upstream cuando corresponda.
6. No escondas la carencia mediante una implementación duplicada en North.
7. No declares resuelto un caso que depende de una versión aún no publicada.

North debe reutilizar los contratos efectivos relacionados con perfiles de proveedores, service bindings, model bindings, capabilities, quirks, inferencia, streaming y continuity.

Respeta la separación entre:

- Vendor.
- Wire.
- Service.
- Offering.
- Model.
- Binding.
- Capability.
- Quirk.

No crees un catálogo de modelos en North.

No añadas condiciones específicas para OpenAI, Anthropic, Google, SubQ, Bedrock u otros proveedores.

No reimplementes sus transportes.

No introduzcas reqwest u otro cliente HTTP como alternativa al transporte de inferencia de Norte SDK.

Cuando North necesite transporte para un propósito realmente diferente, debe justificar esa frontera.

## 21. Semántica de inferencia

La inferencia es una capacidad de primera clase de North.

North debe poder:

- Recibir una solicitud de inferencia tipada.
- Resolver un binding autorizado.
- Admitir la ejecución.
- Aplicar límites.
- Observar su lifecycle.
- Ejecutarla utilizando Norte SDK.
- Propagar cancelación.
- Consumir streaming.
- Preservar los resultados.
- Representar resultados parciales cuando proceda.
- Contabilizar usage cuando exista.
- Preservar continuity.
- Clasificar errores.
- Proporcionar el resultado al consumidor autorizado.

North no debe decidir automáticamente qué hacer después de una inferencia.

No implemente un loop tradicional como requisito de toda ejecución.

No impongas que una respuesta que contiene tool calls deba iniciar automáticamente una estrategia concreta de invocación y continuación.

Las primitivas necesarias para componer ese comportamiento deben existir.

La política de composición vendrá después.

## 22. Continuity y respuestas opacas

Extrae las lecciones de Norte SDK y Norte Code.

Preserva correctamente, cuando los contratos del SDK los requieran:

- Identificadores de respuesta.
- Identificadores de requests.
- Identificadores de tool calls.
- Reasoning signatures.
- Bloques opacos.
- Referencias de estado remoto.
- Content parts.
- Usage.
- Resultados parciales.
- Metadatos necesarios para replay de inferencia.

No reconstruyas firmas ni información opaca a partir de texto visible.

No alteres silenciosamente los bloques que deben reproducirse exactamente.

No confundas referencias administrativas con continuidad de inferencia.

No asumas que todos los proveedores permiten reutilizar la misma continuidad después de cambiar de modelo, servicio, wire o binding.

Respeta sus contratos efectivos.

No almacenes secretos o datos sensibles en telemetría por necesidad de preservar continuidad.

## 23. ICR: integración real y tipada

North debe consumir ICR desde su primera arquitectura funcional.

Investiga:

- API pública efectiva.
- Esquemas.
- Versiones.
- Modelo de resolución.
- Modelo de evidencia.
- Offering y bindings.
- Representación de capacidades.
- Condiciones.
- Conocimiento desconocido.
- Disputas.
- Quirks.
- Identidad de revisiones.
- Materialización.
- Forma de distribución disponible.

No presupongas una API de ICR que todavía no existe.

Diseña una frontera de consumo pequeña, utilizando sus tipos cuando sean apropiados.

ICR debe poder contribuir a la resolución y validación de configuraciones de inferencia, bindings y capacidades respaldadas por conocimiento del registro.

No transformes North en un segundo registry.

No copies el conocimiento de ICR en tablas estáticas.

No conviertas hechos descriptivos de ICR en permisos del runtime.

La autoridad del host, las restricciones de seguridad y la validación del SDK conservan su propia semántica.

Distingue:

- Capability conocida.
- Capability no soportada.
- Capability desconocida.
- Condiciones de soporte.
- Evidencia en disputa.
- Capacidad declarada por el usuario o consumidor.
- Capacidad validada por el SDK.
- Autorización efectiva del runtime.

No conviertas `unknown` en `false` o `true` por conveniencia.

No asumas que un modelo soporta una operación solamente porque el proveedor la ofrece.

Preserva la separación entre servicio, wire, offering, modelo y operación.

La integración con ICR debe poder utilizarse efectivamente mediante configuración o composición de North, sin necesitar un plugin.

North debe poder ejecutar inferencia mediante bindings explícitos cuando ICR no esté disponible, cuando un proveedor personalizado no esté registrado o cuando no exista conocimiento suficiente.

ICR es una integración real, no una dependencia semántica obligatoria para todas las ejecuciones.

Si ICR no ofrece una distribución publicada adecuada, documenta la resolución exacta y reproducible utilizada. No confundas esta situación con Norte SDK, cuyo consumo desde crates.io sí es obligatorio.

No implementes agentes de exploración, actualizaciones del registry, campañas de investigación ni mantenimiento de ICR dentro de North.

## 24. RAEP: reference-driven, no reimplementación

Lee la especificación normativa y la implementación efectiva de RAEP 2.

Estudia:

- Handshake.
- Framing.
- Negociación.
- Identidades.
- Conexiones.
- Attachments.
- Controller y observer.
- Takeover.
- Autorización protocolaria.
- Operaciones.
- Interacciones.
- Events.
- ACK.
- Replay.
- Reconnect.
- Journal.
- Correlación.
- Fencing.
- Cancelación.
- Errores.
- Límites.
- Conformidad.

No asumas que todos estos conceptos se exponen exactamente mediante los nombres utilizados históricamente en Norte Code.

Comprueba los contratos reales.

Utiliza las bibliotecas oficiales de RAEP.

No implementes un cliente RAEP alternativo.

No implementes otro parser de frames.

No implementes otro journal de replay protocolario.

No implementes ACK, reconexión, retry protocolario o correlación paralelos cuando RAEP ya los proporciona.

No implementes un protocolo particular de North encima de RAEP para eludir su modelo de operaciones.

No conserves compatibilidad con RAEP 1.

No introduzcas flags de compatibilidad, pilotos alternativos ni servidores históricos.

La integración de RAEP debe ser la frontera externa normal del daemon.

## 25. Independencia del runtime respecto a RAEP

El runtime debe poder utilizarse embebido sin iniciar un servidor RAEP.

El dominio no debe depender de frames, WebSocket, SSE, conexiones de red o tipos propios del protocolo.

Una ejecución interna y una ejecución iniciada mediante RAEP deben utilizar los mismos mecanismos autoritativos.

El daemon es un adapter y composition root.

No debe contener una implementación alternativa de lifecycle, permisos, inferencia, persistencia u operaciones.

Si RAEP requiere una entidad protocolaria denominada sesión, define explícitamente su correspondencia con el estado y ejecución de North.

No conviertas automáticamente la sesión protocolaria en la entidad fundamental de todo el runtime.

## 26. Journal protocolario frente a persistencia de dominio

Diferencia claramente:

- Journal necesario para replay de RAEP.
- Estado autoritativo de North.
- Registro durable de ejecuciones.
- Registro de efectos.
- Observaciones.
- Proyecciones.
- Historial de aplicación, si se construye externamente.

El journal de RAEP no es automáticamente la base de datos del runtime.

La persistencia de North no debe convertirse en una segunda implementación de RAEP.

El composition root debe configurar los backends necesarios sin crear propietarios duplicados del mismo estado.

Documenta cómo se relacionan los distintos commits durables y qué sucede cuando el proceso falla entre ellos.

## 27. Fencing de RAEP

Investiga específicamente las garantías y correcciones relacionadas con RAEP #3.

Norte Code identificó un problema de TOCTOU entre comprobar autoridad y admitir una operación.

No copies una solución que dependa únicamente de consultar si el controlador sigue siendo vigente y posteriormente iniciar un efecto.

La admisión debe tener un punto de linearización definido.

Investiga cómo utiliza RAEP su autoridad vigente y los mecanismos de admission, lease y fencing que existan efectivamente en la versión seleccionada.

Distingue:

- Comprobación de autoridad.
- Admisión de una operación.
- Reserva de estado.
- Inicio de un efecto.
- Confirmación durable.
- Takeover.
- Revocación.
- Expiración.
- Resultado indeterminado.

No mantengas un lock global durante I/O externo.

No permitas que una autorización antigua se utilice indefinidamente.

No presentes como resuelto un problema de fencing que solamente ha sido probado en condiciones secuenciales.

Si RAEP requiere una corrección upstream, presenta evidencia reproducible y utiliza su mecanismo oficial de contribución.

No modifiques silenciosamente el protocolo dentro de North.

---

# PARTE VII — EJECUCIÓN, ESTADO Y GARANTÍAS FUNDAMENTALES

## 28. Modelo de ejecución

Define con precisión la unidad fundamental de ejecución.

No presupongas un agente, turno, job o sesión.

Determina qué necesita una ejecución para:

- Ser identificada.
- Ser admitida.
- Iniciarse.
- Utilizar capacidades.
- Mantener estado.
- Observar progreso.
- Gestionar intentos.
- Propagar cancelación.
- Respetar límites.
- Establecer un resultado.
- Recuperarse cuando sea posible.
- Ser supervisada.

Distingue execution, attempt, invocation y effect cuando sus lifecycles sean diferentes.

No crees varios mecanismos competidores de ejecución.

El mecanismo debe poder servir para inferencia aislada, varias operaciones compuestas y futuras estrategias complejas.

## 29. Un solo lifecycle autoritativo

Esta es una de las principales lecciones de Norte Code.

En Norte Code existieron rutas divergentes, incluyendo `collect_turn_events()` y `spawn_delegation_drain()`, donde el camino del cliente realizaba responsabilidades completas de lifecycle y el camino delegado solamente observaba parte de los eventos.

North no debe repetir ese error.

La ejecución debe tener el mismo lifecycle fundamental independientemente de si se origina:

- Desde la CLI.
- Desde RAEP.
- Desde un consumidor embebido.
- Desde una operación interna.
- Desde una futura extensión.
- Desde una composición autónoma.

No puede existir un camino privilegiado que contabilice, persista o finalice correctamente solamente cuando hay un cliente observando.

El lifecycle pertenece al runtime, no al consumidor de eventos.

Un consumidor desconectado no debe corromper la ejecución.

Un observer lento no debe convertirse accidentalmente en propietario de su progreso.

La pérdida de una notificación no debe equivaler a perder el estado canónico.

## 30. Lifecycle terminal

Define:

- Estados válidos.
- Transiciones permitidas.
- Autoridad de transición.
- Terminalización.
- Cancelación.
- Fallo.
- Rechazo.
- Interrupción.
- Resultado indeterminado.
- Recuperación.

No representes un lifecycle complejo mediante combinaciones ambiguas de flags.

Evita terminalizaciones dobles.

Evita resultados terminales publicados antes de completar las obligaciones durables correspondientes.

Distingue el final del productor del drenaje de consumidores y observadores.

No asumas que todos los clientes recibieron un evento solamente porque el runtime lo publicó.

## 31. Cancelación y supervisión

La cancelación debe propagarse de forma estructurada.

Estudia:

- Cancelación previa a la admisión.
- Cancelación durante espera.
- Cancelación durante inferencia.
- Cancelación durante streaming.
- Cancelación durante una operación.
- Cancelación de trabajo relacionado.
- Cancelación durante persistencia.
- Cancelación durante shutdown.
- Efectos externos que no pueden revertirse.

No implementes fire-and-forget sin ownership ni supervisión.

Cada tarea iniciada por el runtime debe tener un propietario y un lifecycle definido.

Los workers deben poder detenerse y liberar recursos.

No prometas que cancelar una operación revierte un efecto que ya ocurrió.

No permitas que el abandono de una future deje una reserva, permiso, lock, proceso o ejecución en estado indefinido sin que pueda detectarse.

## 32. Concurrencia y scheduling

Distingue:

- Mecanismo de ejecución.
- Admisión.
- Límites.
- Reservas.
- Scheduling.
- Política de prioridad.
- Fairness.
- Composición de trabajo.

El runtime puede imponer límites y garantías de aislamiento.

No debe imponer una estrategia particular de multiagent, FIFO, prioridades o workflows sin justificación.

Investiga necesidades reales de scheduling antes de crear un scheduler extensible.

No construyas un motor distribuido de scheduling.

No crees colas ilimitadas.

No mantengas locks globales durante operaciones asíncronas externas.

No conviertas una ejecución lenta en un bloqueo de todas las ejecuciones independientes.

Evita bloqueos, starvation y crecimiento indefinido de recursos.

Cuando exista trabajo pendiente durable, define la diferencia entre reservado, reclamado, iniciado y concluido.

Una reserva pendiente no debe ser equivalente a un efecto realizado.

## 33. Efectos externos e incertidumbre

Una operación puede modificar el mundo externo.

La persistencia local no garantiza automáticamente exactamente una ejecución del efecto externo.

Define los límites de las garantías.

Representa explícitamente:

- Efecto no iniciado.
- Efecto admitido.
- Efecto en progreso.
- Efecto confirmado.
- Efecto rechazado.
- Efecto fallido.
- Efecto indeterminado.

Utiliza solamente las distinciones justificadas por el modelo final.

No conviertas automáticamente un timeout en un fallo definitivo.

No conviertas un fallo de comunicación en evidencia de que el efecto no ocurrió.

No repitas automáticamente operaciones cuyo resultado sea indeterminado.

No implementes un EffectJournal fail-open.

No afirmes exactly-once frente a sistemas externos sin una garantía real de idempotencia o una transacción compartida.

## 34. Estado autoritativo

Diseña el modelo de estado necesario para el runtime sin convertir North en una base de datos.

Audita la necesidad de:

- Identidad.
- Records.
- Revisiones.
- Referencias.
- Namespaces.
- Ownership.
- Transacciones.
- Journal.
- Blobs.
- Queries.
- CAS.
- Checkpoints.
- Proyecciones.

No apruebes todos automáticamente.

Distingue estado canónico, estado derivado, caché, observación y representación.

Un evento observado no debe sustituir el estado autoritativo cuando la consistencia requiere consultarlo.

Define las invariantes de escritura, lectura y transición.

## 35. Persistencia

Selecciona un backend inicial justificado por las necesidades reales.

SQLite es un candidato natural por las lecciones de Norte Code, no una decisión exenta de auditoría.

No implementes tres motores de persistencia por paridad histórica.

No reproduzcas Memory, JSONL y SQLite simplemente porque existían.

Una implementación en memoria para pruebas puede ser razonable si no inventa una semántica diferente de producción.

Diseña la frontera de persistencia en torno a invariantes, no a las capacidades particulares de un backend.

Investiga:

- Atomicidad.
- Durabilidad.
- Transacciones.
- Concurrencia.
- CAS.
- Restricciones de integridad.
- Migraciones.
- Recovery.
- Escrituras parciales.
- Corrupción.
- Ownership de la base de datos.
- Shutdown.
- Lectores concurrentes.
- Crecimiento de almacenamiento.

No introduzcas event sourcing global sin demostrar su necesidad.

No implementes un ORM propio.

No abstraigas SQL hasta ocultar los costes reales de consultas y transacciones.

## 36. Lecciones concretas de persistencia histórica

Si alguna funcionalidad necesita relaciones entre records, garantiza:

- Existencia de referencias.
- Restricciones de ownership.
- Integridad de relaciones.
- Prevención de ciclos cuando sean inválidos.
- Consistencia ante escrituras concurrentes.
- Comportamiento definido ante eliminación.

Si se utiliza un formato append-only o JSONL:

- Define atomicidad efectiva.
- Detecta registros incompletos.
- Define recuperación del final truncado.
- No realices I/O bloqueante sobre threads asíncronos sin control.
- Especifica las garantías de sincronización.
- No prometas seguridad frente a múltiples escritores si no existe.

Si no utilizamos ese formato, no introduzcas estas implementaciones innecesariamente.

Recupera las invariantes, no el backend histórico.

## 37. Fork y rewind quedan fuera

No implementes fork, rewind, branching conversacional, undo o redo como funcionalidades del core.

Si las primitivas necesarias son legítimas para el modelo de estado, deben permitir que consumidores futuros compongan estos comportamientos sin modificar North.

La semántica de una revisión y la semántica de retroceder una conversación son responsabilidades distintas.

No diseñes toda la persistencia alrededor de un futuro sistema de fork.

No prometas que revertir estado revierte efectos externos.

## 38. Estado e inferencia

No mezcles el estado canónico con el contexto efectivo enviado al proveedor.

La futura construcción de contexto debe poder leer y proyectar estado mediante contratos autorizados.

Una transformación del contexto no debe mutar automáticamente el estado histórico.

No implementes selección, pruning, compaction, recall ni memoria en esta fase.

Preserva las garantías necesarias para que esas estrategias puedan implementarse posteriormente:

- Identidad.
- Acceso autorizado.
- Consistencia de lecturas.
- Revisiones cuando correspondan.
- Integridad de la continuidad.
- Protección de restricciones obligatorias.
- Separación entre datos canónicos y proyecciones.

---

# PARTE VIII — EXTENSIBILIDAD SIN PLUGINS FUNCIONALES

## 39. Definición de extensión

Una extensión es una unidad de comportamiento que participa en North mediante contratos públicos.

No necesariamente implica un plugin dinámico.

No necesariamente implica una biblioteca nativa.

No necesariamente implica WASM.

No necesariamente implica un proceso separado.

Distingue el modelo semántico de extensión del mecanismo de distribución y carga.

Primero define cómo se amplía y compone el runtime.

No comiences por una ABI de plugins.

## 40. Prohibición de plugins en esta etapa

No crear:

- Plugin de compaction.
- Plugin de memory.
- Plugin de multiagent.
- Plugin de TODO.
- Plugin de shell.
- Plugin de filesystem.
- Plugin de browser.
- Plugin de MCP.
- Plugin de skills.
- Plugin de model catalog.
- Plugin de retry.
- Plugin de fallback.
- Plugin de context management.
- Plugin de approval.
- Plugin de planificación.
- Plugin de telemetry.
- Plugin de session titles.
- Plugins oficiales.
- Plugins bundled.
- Built-ins de comportamiento.
- Paquetes de extensiones.
- Marketplace.
- Ecosistema de distribución.
- Demos funcionales tratadas como producto.

Tampoco introduzcas esas funcionalidades dentro del core bajo otro nombre.

No debe existir un camino especial reservado a extensiones oficiales.

La fase actual se concentra exclusivamente en mecanismos y contratos.

Las implementaciones pequeñas utilizadas únicamente por pruebas de contratos y conformidad están permitidas.

Deben ser fixtures de test, no extensiones de producto, no paquetes distribuibles y no comportamientos predeterminados ocultos.

## 41. Operaciones y capacidades

Investiga cómo unificar los mecanismos comunes de registro, resolución, descubrimiento, invocación y autorización de operaciones.

Considera las necesidades de:

- Tools.
- Actions.
- Commands.
- Resources.
- Interactions.
- Representaciones.
- Observaciones.
- Operaciones internas.

No construyas un registry independiente por cada categoría sin justificación semántica.

Tampoco unifiques categorías que tienen requisitos legítimamente diferentes solamente para reducir código.

Una tool que se presenta a un modelo y una operación administrativa pueden compartir infraestructura, pero no necesariamente permisos, formato o semántica de exposición.

Define los contratos públicos de forma que futuras extensiones puedan introducir capacidades sin modificar el core, el daemon o la CLI.

El registro de una capacidad no debe depender de añadir manualmente un caso al transporte.

## 42. Eliminar la desconexión histórica de Norte Code

Uno de los mayores errores históricos fue tener un registro de extensiones que no se reflejaba genéricamente en los clientes.

El daemon exponía operaciones concretas predefinidas.

El cliente necesitaba saber qué extensión existía y cómo utilizarla.

Una extensión como Summary aparecía en múltiples fronteras que no deberían conocerla.

North debe impedir arquitectónicamente esta situación.

Ninguna operación nueva legítimamente registrada debe requerir:

- Añadir su nombre al daemon.
- Crear una ruta de transporte particular.
- Añadir una variante especial al dispatcher de la CLI.
- Modificar el manifiesto fundamental.
- Introducir una autorización manual diferente.
- Añadir conocimiento de su política al core.

El descubrimiento, autorización e invocación deben consumir los contratos registrados mediante mecanismos comunes.

Esto debe probarse sin construir un plugin funcional.

## 43. Registro y composición

Define:

- Identidad de capacidades.
- Ownership.
- Scope.
- Descriptores.
- Versiones cuando sean necesarias.
- Dependencias.
- Colisiones.
- Duplicados.
- Registro.
- Resolución.
- Visibilidad.
- Autorización.
- Lifecycle.
- Orden de composición.
- Comportamiento ante errores.

No presupongas hot reload.

No presupongas reemplazo durante una operación activa.

No diseñes un sistema de resolución de dependencias equivalente a Cargo para las extensiones.

Si una capacidad cambia mientras existe una invocación, define qué contrato conserva esa invocación y cuándo se aplica el cambio.

Evita que una operación utilice accidentalmente una combinación inconsistente de configuraciones, capacidades o grants de generaciones diferentes.

## 44. Interacciones genéricas

No introduzcas un tipo fundamental denominado ApprovalReview como única forma de interacción.

Una interacción puede representar:

- Solicitud de información.
- Selección.
- Confirmación.
- Aportación de datos.
- Autorización.
- Intercambio relacionado con una operación.

El runtime debe proteger:

- Identidad.
- Correlación.
- Participantes autorizados.
- Scope.
- Expiración.
- Cancelación.
- Consumo.
- Autoridad vigente.
- Fencing.
- Privacidad.

La semántica particular de la interacción corresponde al consumidor o futura extensión.

Una interacción no debe convertirse automáticamente en un mensaje público de historial.

No publiques payloads privados a observadores no autorizados.

## 45. Representaciones sin interfaz

No crear componentes visuales.

No crear un renderer genérico.

No inventar un DSL de interfaces.

No trasladar widgets, pestañas, layouts, navegadores de transcript ni componentes históricos de Norte Code.

Si una capacidad necesita describir su representación externa, utiliza los contratos existentes de RAEP cuando corresponda.

Define únicamente la semántica mínima necesaria para transportar y consumir datos de una operación.

La CLI puede presentar resultados textuales o formatos estructurados de manera genérica.

La futura UI no debe condicionar la arquitectura de North.

---

# PARTE IX — SEGURIDAD Y AUTORIDAD

## 46. Modelo de confianza

Define qué código es confiable y qué autoridad posee.

Distingue:

- Código del runtime.
- Código enlazado por la composición.
- Backends.
- Consumidores embebidos.
- Clientes remotos.
- Datos externos.
- Respuestas del modelo.
- Futuras extensiones.
- Proveedores externos.

Un proceso con código Rust nativo confiable no se convierte en un sandbox porque reciba un objeto de permisos.

No prometas aislamiento de código nativo malicioso dentro del mismo proceso sin un mecanismo real que lo garantice.

No construyas todavía un sandbox universal ni un sistema de plugins dinámicos.

Documenta explícitamente qué garantías existen y cuáles no.

## 47. Autoridad fundamental

El enforcement de autoridad no puede delegarse completamente a políticas voluntarias.

El runtime debe poder decidir si una operación está autorizada.

Estudia:

- Principals.
- Ownership.
- Scopes.
- Grants.
- Delegación.
- Revocación.
- Admisión.
- Restricciones.
- Fencing.
- Recursos.
- Límites.

No crees un sistema de IAM universal.

Define la semántica mínima necesaria para los consumidores legítimos de North.

Una capacidad registrada no implica que cualquier consumidor pueda invocarla.

La autorización de discovery y la autorización de invocación son problemas relacionados, pero no necesariamente idénticos.

Los grants deben tener alcance explícito.

No permitas escalación implícita de privilegios al componer capacidades.

## 48. Revocación y operaciones activas

Define qué significa revocar una autoridad.

Determina:

- Qué operaciones futuras deben rechazarse.
- Qué operaciones pendientes pierden admisión.
- Qué sucede con operaciones previamente admitidas.
- Qué sucede con efectos externos en progreso.
- Qué sucede con resultados y observaciones.
- Qué ocurre con lecturas abiertas.
- Qué ocurre con interacciones pendientes.

No implementes una revocación que solamente oculta una acción en la CLI.

El rechazo debe producirse en la frontera autoritativa.

Las comprobaciones no deben depender de que el consumidor coopere.

## 49. Fencing y TOCTOU

No confíes en una comprobación de permisos realizada mucho antes del efecto.

Define los puntos de linearización de operaciones críticas.

Revalida cuando corresponda.

Distingue entre una autoridad consultada, una admisión consumible y una autorización durable para confirmar efectos.

No mantengas una capacidad mutable de escritura indefinida que sobreviva a la revocación sin semántica explícita.

Prueba las carreras relevantes con barreras o mecanismos deterministas.

No utilices únicamente sleeps y esperanzas de reproducir condiciones de carrera.

## 50. Recursos, credenciales y límites

Protege credenciales y referencias sensibles.

No almacenes secretos en manifests, logs, telemetry, errores serializados, transcript ni fixtures.

No uses credenciales personales en CI.

No implementes un secret manager universal si el problema puede resolverse mediante una dependencia o frontera pequeña.

Define restricciones de tamaño, concurrencia y consumo cuando North sea responsable de admitir recursos.

Evita payloads ilimitados.

Evita buffers ilimitados.

Evita streams sin cancelación o ownership.

Evita handles y archivos huérfanos.

No implementes herramientas de filesystem, shell, red o browser ahora.

Pero las futuras operaciones que utilicen esos recursos deben poder someterse a los mecanismos de autoridad, lifecycle y límites sin reescribir North.

---

# PARTE X — ERRORES, OBSERVABILIDAD Y RECUPERACIÓN

## 51. Modelo de errores

Define errores tipados que permitan tomar decisiones correctas.

Distingue, cuando corresponda:

- Configuración inválida.
- Contrato inválido.
- Identidad desconocida.
- Operación no disponible.
- Permiso denegado.
- Autoridad revocada.
- Conflicto de estado.
- Límite excedido.
- Cancelación.
- Timeout.
- Error de transporte.
- Error de proveedor.
- Error de persistencia.
- Resultado indeterminado.
- Violación de invariante.

No reproduzcas una jerarquía de errores excesivamente grande.

No pierdas información útil convirtiendo todo en `String`.

No devuelvas secretos en errores.

No confundas un rechazo previo a la ejecución con un fallo posterior al inicio de un efecto.

No utilices `unwrap`, `expect` o `panic` como estrategia de recuperación frente a datos externos inválidos.

Las invariantes internas que legítimamente justifiquen un panic deben ser explícitas.

## 52. Recovery

Recuperar estado no equivale a decidir continuar automáticamente.

El runtime debe poder representar el estado recuperado y la incertidumbre asociada.

No reejecutes automáticamente una inferencia o herramienta solamente porque existe una conexión nueva.

No repitas efectos externos como estrategia de reparación.

No reconstruyas estado canónico a partir de eventos incompletos sin verificar sus garantías.

Define qué puede recuperarse después de:

- Desconexión.
- Reinicio del daemon.
- Shutdown controlado.
- Terminación abrupta.
- Fallo de persistencia.
- Fallo de transporte.
- Cancelación.
- Efecto externo indeterminado.

Un caso irrecuperable debe representarse honestamente.

No bloquee todas las ejecuciones independientes por la existencia de un registro ambiguo, salvo que una invariante global realmente lo requiera.

## 53. Observabilidad

Reutiliza la instrumentación existente de Norte SDK, incluyendo sus mecanismos de OpenTelemetry cuando estén disponibles en la versión publicada utilizada.

No instrumentes nuevamente la misma solicitud de proveedor como si fueran dos inferencias distintas.

Distingue observaciones:

- De proveedor.
- De transporte.
- De inferencia.
- De ejecución.
- De operación.
- De persistencia.
- De scheduling.
- De interacción.
- De recuperación.

Define qué observaciones son autoritativas y cuáles derivadas.

La observabilidad no debe convertirse en otro lifecycle.

No permitas que un exporter lento bloquee operaciones fundamentales.

No utilices logs como única fuente de estado de ejecución.

No almacenes datos sensibles por defecto.

## 54. Usage y contabilidad

Preserva usage proporcionado por Norte SDK.

No inventes token counts mediante aproximaciones arbitrarias.

No conviertas ausencia de usage en cero.

Distingue uso conocido, parcial, desconocido y agregado cuando corresponda.

Contabiliza intentos fallidos cuando exista evidencia de consumo.

Evita doble contabilización durante retry, reconnect, replay o recuperación.

No confundas coste monetario estimado con usage real.

No mantengas tablas estáticas de pricing en North.

La futura asignación de presupuestos puede ser política externa.

El enforcement de límites admitidos y el registro de consumo pertenecen a las garantías que deben auditarse.

---

# PARTE XI — DAEMON Y CLI

## 55. Daemon

El daemon es la composición ejecutable normal del runtime.

Debe:

- Resolver configuración.
- Construir dependencias.
- Inicializar persistencia.
- Configurar Norte SDK.
- Configurar la integración con ICR.
- Construir el runtime.
- Exponerlo mediante RAEP.
- Gestionar inicio y shutdown.
- Gestionar errores de inicialización.
- Liberar recursos.

No debe implementar decisiones particulares de agentes.

No debe contener un dispatcher por funcionalidad.

No debe poseer otra implementación de execution, authority, state o inferencia.

No debe ser una condición necesaria para ejecutar el runtime embebido.

## 56. Únicamente CLI

North tendrá una única aplicación cliente oficial en esta etapa: la CLI.

No crear:

- TUI.
- GUI.
- Web UI.
- SDK cliente adicional.
- `north-client`.
- `north-remote-client`.
- `north-wire` como protocolo paralelo.
- Adaptadores históricos de Norte Code.
- Clientes específicos de extensiones.

RAEP Client ya es el cliente.

Utilízalo.

## 57. Aislamiento estricto del mecanismo comunicativo de CLI

La CLI contiene dos responsabilidades conceptualmente diferentes.

### Responsabilidad A: comunicación con el runtime

Esta parte debe conocer exclusivamente la API pública de `raep-client` y los contratos protocolarios públicos que necesite para utilizarla.

Debe descubrir, invocar, observar y consumir capacidades mediante RAEP.

No debe importar el runtime interno.

No debe importar implementaciones de persistencia.

No debe importar el plugin host.

No debe importar políticas de ejecución.

No debe importar tipos privados de North.

No debe acceder directamente a la base de datos.

No debe conocer extensiones particulares.

No debe implementar su propio cliente de RAEP.

No debe gestionar replay, ACK, reconnection o framing nuevamente.

La frontera debe ser verificable mediante el grafo de dependencias.

### Responsabilidad B: administración del servicio

La CLI debe poder servir también como herramienta de administración de North.

Puede gestionar operaciones como:

- Iniciar el servicio.
- Detenerlo.
- Consultar su estado.
- Configurar una instancia.
- Localizar la instancia.
- Consultar diagnósticos o logs.
- Gestionar el lifecycle local del daemon.

Estas responsabilidades pertenecen a la composición y administración del servicio, no al mecanismo cliente de RAEP.

Pueden utilizar contratos locales de service management cuando sea necesario.

No utilices esta excepción para introducir un acceso privilegiado de la CLI al estado o ejecución interna.

Iniciar un daemon local no equivale a invocar operaciones directamente sobre su runtime.

Una CLI conectada a una instancia local debe utilizar los mismos contratos protocolarios que una CLI conectada a una instancia remota.

## 58. Experiencia mínima de CLI

La CLI debe ser completamente funcional como cliente real.

Debe poder:

- Iniciar o localizar un daemon.
- Conectarse.
- Autenticarse cuando corresponda.
- Consultar capacidades disponibles.
- Invocar operaciones autorizadas.
- Ejecutar inferencia mediante los contratos expuestos.
- Consumir streaming.
- Recibir resultados.
- Consultar estado autorizado.
- Gestionar cancelación.
- Participar en interacciones genéricas.
- Reconectarse.
- Recuperar información disponible mediante los mecanismos de RAEP.
- Utilizarse de forma headless.

Debe ofrecer una salida humana razonable y, cuando esté justificado, salida estructurada para automatización.

Distingue stdout, stderr y exit codes.

No construyas un framework de renderizado.

No implementes un coding agent interactivo como experiencia obligatoria.

No añadas comandos particulares de extensiones.

Las funcionalidades de servicio pueden tener comandos propios porque pertenecen legítimamente a la administración de North.

## 59. Configuración y deployment

Define una configuración pequeña, tipada y documentada.

No crees sistemas competidores de configuración.

Establece precedencia explícita para defaults, archivos, variables de entorno y argumentos cuando sean necesarios.

No permitas que secretos aparezcan en mensajes de diagnóstico.

Evita defaults inseguros de escucha remota.

Una instancia local debe poder iniciarse sin requerir servicios externos innecesarios.

Documenta correctamente credenciales, paths, ownership de archivos, sockets, ports y lifecycle del servicio según las plataformas efectivamente soportadas.

No prometas soporte para Windows, macOS, Linux, WASM o WASI solamente porque Rust puede compilarlos.

Verifica las plataformas que declares soportadas.

---

# PARTE XII — METODOLOGÍA DE IMPLEMENTACIÓN

## 60. Desarrollo vertical

No repitas el patrón de construir cientos de componentes durante días sin tener un binario funcional.

Después de consolidar la arquitectura, el primer incremento debe producir una ruta vertical real.

El producto debe mantenerse ejecutable en cada checkpoint aceptado.

Orden general:

### Fase 0 — Auditoría y arquitectura

No código de producción.

Investigar dependencias, definir vocabulario, consolidar core, contracts, state, execution, authority, integration y decisiones fundamentales.

### Fase 1 — Primer corte vertical

Implementar la composición mínima necesaria para:

- Construir North.
- Iniciar el daemon.
- Conectar la CLI mediante RAEP.
- Ejecutar una inferencia real mediante Norte SDK.
- Consumir su resultado.
- Detener correctamente el daemon.

Sin agent loop, sin plugins y sin políticas adicionales.

La ejecución debe utilizar mecanismos auténticos de admisión, lifecycle y seguridad acordes al alcance de este corte.

No utilices atajos inseguros destinados a desaparecer posteriormente.

### Fase 2 — Estado y lifecycle

Introducir persistencia y las garantías necesarias de estado, cancelación y recuperación.

Mantener funcional el corte vertical anterior.

### Fase 3 — Contratos de extensibilidad

Introducir las primitivas justificadas de operaciones, composición, layers, discovery, invocation e interactions.

Validarlas mediante consumidores de prueba.

No crear plugins.

### Fase 4 — Integración consolidada

Completar el consumo real de ICR, integración normativa de RAEP y cobertura de Norte SDK.

Los aspectos básicos de estas integraciones deben haberse diseñado desde la fase 0 y estar presentes tan pronto como sean necesarios.

No postergues un problema fundamental de integración hasta el final.

### Fase 5 — Seguridad y resiliencia

Validar revocación, fencing, concurrencia, límites, lifecycle, recuperación y condiciones de fallo.

Las garantías fundamentales deben existir desde el principio; esta fase fortalece su validación, no las añade retroactivamente sobre una arquitectura insegura.

### Fase 6 — Benchmarks, distribución y documentación

Medir, revisar, estabilizar y comprobar el producto completo.

No introducir funcionalidades adicionales.

No convertir las fases en una cascada rígida. Pueden avanzar en paralelo cuando sus contratos y dependencias estén consolidados.

## 61. Control de complejidad

Antes de añadir código, pregunta:

- ¿Ya existe este mecanismo?
- ¿Lo proporciona una dependencia?
- ¿Puede expresarse mediante un contrato existente?
- ¿Estamos resolviendo un problema real?
- ¿Estamos introduciendo una responsabilidad que pertenece a un consumidor?
- ¿Estamos duplicando estado?
- ¿Estamos creando otro camino de lifecycle?
- ¿Estamos añadiendo una abstracción para soportar otra abstracción innecesaria?
- ¿Estamos creando complejidad por miedo a un requisito futuro?

La respuesta correcta puede ser eliminar código.

Practica ingeniería sustractiva.

Si una solución de 40 líneas correctas reemplaza una infraestructura de 400 líneas, prefiérela.

No contabilices la eliminación de tests, documentación o garantías como reducción legítima de complejidad.

No utilices código generado, macros o líneas excesivamente compactadas para aparentar un menor volumen.

## 62. Prohibición de estados intermedios permanentes

No introducir:

- Temporary compatibility layers.
- Legacy paths.
- Pilot modes.
- Shadow runtimes.
- Alternate dispatchers.
- Old/new registries.
- Duplicate clients.
- Provisional persistence.
- TODO críticos.
- Stubs que devuelven éxito.
- Operaciones que solamente funcionan con mocks.
- Flags que mantienen dos arquitecturas competidoras.

Un cambio interno temporal puede existir durante una implementación local, pero no debe terminar como arquitectura aceptada.

Cada PR debe finalizar una responsabilidad coherente.

---

# PARTE XIII — ORQUESTACIÓN DEL TRABAJO

## 63. Responsabilidad del orquestador

El orquestador es responsable de la entrega completa.

No se limita a distribuir tareas.

Debe:

- Entender la arquitectura.
- Resolver dependencias.
- Definir ownership de cambios.
- Revisar resultados.
- Integrar contribuciones.
- Corregir contradicciones.
- Controlar scope.
- Verificar invariantes.
- Coordinar revisiones.
- Gestionar Git.
- Ejecutar validaciones.
- Completar merges.
- Mantener documentación.
- Eliminar deuda introducida.

No delegues decisiones fundamentales a subagentes aislados sin consolidación.

No aceptes informes de éxito sin revisar el código, pruebas y resultado integrado.

## 64. Trabajo de subagentes

Cada subagente debe recibir:

- Objetivo.
- Contexto.
- Frontera de responsabilidad.
- Documentos normativos.
- Dependencias.
- Archivos bajo ownership.
- Invariantes.
- No-goals.
- Criterios de aceptación.
- Comandos de validación.
- Restricciones Git.
- Requisitos de documentación.
- Resultado esperado.

Los subagentes no deben crear nuevas arquitecturas localmente para resolver sus tareas.

Si detectan una carencia de contrato, deben presentar el hallazgo al orquestador.

No inventar una abstracción paralela para evitar coordinarse.

## 65. Paralelismo

Trabaja en paralelo sobre responsabilidades independientes.

Evita que múltiples agentes modifiquen simultáneamente la misma frontera sin coordinación.

No utilices subagentes como una multiplicación indiscriminada de generación de código.

Utilízalos especialmente para:

- Investigación.
- Auditoría.
- Implementaciones independientes.
- Casos negativos.
- Revisión adversarial.
- Performance.
- Seguridad.
- Integración.
- Revisión de dependencias.
- Documentación.
- Validación de releases.

Los subagentes de auditoría no deben ser los únicos responsables de revisar su propio código.

Las revisiones materiales requieren una perspectiva independiente.

## 66. Consolidación

Después de cada frente:

1. Inspecciona cambios efectivos.
2. Verifica que respetan el contrato.
3. Comprueba integraciones.
4. Elimina duplicaciones introducidas.
5. Ejecuta validaciones.
6. Solicita revisión independiente.
7. Corrige hallazgos.
8. Actualiza documentación.
9. Integra el cambio.
10. Elimina ramas y worktrees temporales cuando sea seguro.

No acumules contribuciones sin integrar durante periodos prolongados.

No permitas que cada subagente cree su propia interpretación del dominio.

## 67. Informes

No enviar informes basados únicamente en cantidad de commits, líneas o tests.

Un informe debe distinguir:

- Qué se implementó.
- Qué se verificó efectivamente.
- Qué resultados se observaron.
- Qué limitaciones existen.
- Qué decisiones se tomaron.
- Qué garantías permanecen pendientes.
- Qué se eliminó.
- Qué integración real funciona.
- Estado Git.
- Estado CI.

No utilices porcentajes de avance inventados.

No presentes una compilación de bibliotecas como evidencia de un binario funcional.

No presentes una prueba mock como evidencia de inferencia real.

No declares recovery, fencing o seguridad resueltos si solamente existe una prueba superficial.

---

# PARTE XIV — PRUEBAS Y CONFORMIDAD

## 68. Filosofía de pruebas

Prueba contratos e invariantes, no detalles internos accidentales.

Prioriza:

- Pruebas unitarias semánticas.
- Pruebas de contratos de traits.
- Conformidad de backends cuando existan varias implementaciones.
- Pruebas de integración.
- Pruebas end-to-end.
- Pruebas negativas.
- Condiciones de carrera deterministas.
- Fault injection.
- Pruebas de lifecycle.
- Pruebas de recuperación.
- Pruebas de límites.
- Pruebas del binario.

No escribas cientos de tests redundantes para inflar métricas.

No elimines tests que protegen invariantes legítimas para reducir LOC.

No crees fixtures que dependan de servicios externos no controlados para el CI ordinario.

## 69. Fixtures permitidas

Puedes crear implementaciones de prueba pequeñas que consuman los contratos públicos.

Deben demostrar:

- Sustitución de una implementación.
- Registro de una operación desconocida previamente por el core.
- Descubrimiento autorizado.
- Invocación.
- Observación.
- Composición.
- Denegación.
- Revocación.
- Manejo de errores.
- Cancelación.
- Lifecycle.

Estas fixtures no son plugins del producto.

No deben distribuirse con North.

No deben convertirse en una API privilegiada de producción.

Una prueba de extensibilidad debe demostrar que una nueva operación no requiere modificar el daemon ni la CLI.

## 70. Matriz de aceptación fundamental

Crea y mantén una matriz de aceptación con criterios verificables.

Debe cubrir, como mínimo:

| Área | Evidencia requerida |
|---|---|
| Build | Workspace y binario real compilan |
| Dependency boundaries | Grafo de dependencias correcto |
| SDK | Dependencias efectivas desde crates.io |
| Inference | Solicitud y resultado reales |
| Streaming | Consumo y terminalización correctos |
| ICR | Resolución efectiva utilizada por North |
| Explicit bindings | Funcionamiento sin ICR cuando corresponde |
| Embedded runtime | Ejecución sin RAEP |
| Daemon | Instancia real funcional |
| CLI | Comunicación mediante RAEP Client |
| Discovery | Operaciones registradas visibles genéricamente |
| Invocation | Operación desconocida invocada sin cambios de core |
| Authority | Lecturas y escrituras autorizadas |
| Revocation | Rechazo efectivo después de revocación |
| Fencing | Carreras con autoridad obsoleta |
| Interaction | Respuestas correlacionadas y autorizadas |
| Cancellation | Liberación y terminalización coherentes |
| State | Consistencia transaccional |
| Concurrency | Ejecuciones independientes |
| Backpressure | Comportamiento acotado |
| Recovery | Reinicio y reapertura |
| Unknown effects | Representación honesta sin duplicación |
| Reconnect | Recuperación protocolaria sin reiniciar trabajo |
| Usage | Contabilización sin doble conteo |
| Continuity | Preservación de información opaca |
| Isolation | Separación de scopes según garantías declaradas |
| Shutdown | Liberación de recursos |
| Documentation | Correspondencia con código real |
| Git | Ramas y PR coherentes |
| Distribution | Instalación limpia del candidato |

Añade casos derivados de las auditorías históricas que correspondan a la arquitectura finalmente aprobada.

No declares aplicable un criterio de una funcionalidad excluida.

## 71. Pruebas de carrera

Prueba explícitamente, según el modelo final:

- Revocación contra invocación.
- Takeover contra respuesta de interacción.
- Cancelación contra terminalización.
- Shutdown contra admisión.
- Escrituras concurrentes.
- Recovery contra nueva ejecución.
- Reconnect contra publicación de resultados.
- Saturación contra ejecuciones independientes.
- Conflictos de ownership.
- Cambio de configuración contra ejecución activa.
- Fallo de persistencia contra inicio de efecto.

Utiliza coordinación determinista.

No bases la corrección de concurrencia exclusivamente en pruebas con sleeps.

## 72. End-to-end

La prueba integral debe utilizar el binario real de North.

No una biblioteca auxiliar.

No un servidor piloto.

No una ruta experimental.

No un ejemplo aislado que evita el composition root.

Debe validar procesos reales, una instancia efectiva de persistencia, el cliente RAEP y la ruta completa de ejecución.

Mantén una suite determinista para CI mediante un backend de inferencia controlado y utiliza pruebas live separadas cuando existan credenciales legítimas.

La prueba live debe utilizar la integración normal de producción, no una ruta especial.

No declares una prueba live ejecutada si no existe evidencia.

---

# PARTE XV — PERFORMANCE Y BENCHMARKS

## 73. Performance como propiedad arquitectónica

North debe ser pequeño también en costes de ejecución.

Evita:

- Copias innecesarias.
- Serialización repetida.
- Materialización masiva de estado.
- Clones de historiales completos.
- Consultas redundantes.
- Lecturas completas para extraer un dato pequeño.
- Locks globales.
- Fanout ilimitado.
- Tareas huérfanas.
- Buffers sin límites.
- Despacho indirecto innecesario.
- Duplicación de journals.
- Reconstrucciones repetidas de requests.

No introduzcas optimizaciones prematuras que compliquen el modelo.

Mide antes de añadir complejidad.

## 74. Benchmarks reproducibles

Crea benchmarks relacionados con las primitivas reales.

No benchmarks comerciales de modelos.

No comparaciones sesgadas que favorezcan un proveedor.

No utilices SubQ u otro proveedor como requisito predeterminado.

Mide por separado:

- Coste del proveedor.
- Tiempo de inferencia.
- TTFT cuando corresponda.
- Overhead de North.
- Coste de dispatch.
- Coste de observación.
- Persistencia.
- Queries.
- Concurrencia.
- Cancelación.
- Recovery.
- Fanout.
- Backpressure.
- Crecimiento de memoria.
- Crecimiento de almacenamiento.
- Shutdown.

Utiliza fixtures deterministas para aislar costes del runtime.

No atribuyas latencia del proveedor a North.

No confundas la ausencia de instrumentación con coste cero.

Registra:

- Commit exacto.
- Comando.
- Configuración.
- Backend.
- Plataforma.
- Hardware relevante.
- Workload.
- Tamaño de muestra.
- Resultados.
- Limitaciones.

Los benchmarks deben poder reproducirse.

## 75. Medición de complejidad

Registra, cuando sea útil:

- LOC de producción.
- LOC de tests.
- LOC de documentación.
- Dependencias.
- Crates.
- Superficie pública.
- Traits públicos.
- Caminos de ejecución.
- Mecanismos de registro.
- Implementaciones de lifecycle.
- Backends.
- Tamaño del binario.

No conviertas estas métricas en objetivos manipulables.

No compares North con todo Norte Code como si implementaran idéntico alcance.

Compara responsabilidades equivalentes y documenta las funcionalidades deliberadamente excluidas.

---

# PARTE XVI — DOCUMENTACIÓN

## 76. Documentación desde el inicio

La documentación debe ser parte del código y de cada cambio.

No se deja para el final.

Antes de implementar, deben existir documentos que consoliden principios, arquitectura, vocabulario, fronteras y decisiones.

No generes una colección gigantesca de documentos redundantes.

Establece una estructura documental pequeña, navegable y autoritativa.

Como mínimo considera:

- `README.md`.
- `AGENTS.md`.
- `CONTRIBUTING.md`.
- `ARCHITECTURE.md`.
- Licencia.
- Glosario.
- Referencias normativas.
- Decisiones arquitectónicas.
- Modelo de ejecución.
- Modelo de estado.
- Modelo de autoridad.
- Contratos de extensibilidad.
- Fronteras de dependencias.
- Guía de configuración.
- Guía de CLI.
- Criterios de aceptación.
- Benchmarks reproducibles.

Puedes consolidar documentos relacionados.

No dupliques definiciones del glosario en múltiples sitios.

## 77. README

El README debe explicar con claridad:

- Qué es North.
- Qué problema resuelve.
- Qué no es.
- Su relación con Norte SDK.
- Su relación con RAEP.
- Su integración con ICR.
- Su filosofía de composición.
- Su frontera de extensibilidad.
- Su estado actual.
- Cómo compilar.
- Cómo iniciar el daemon.
- Cómo utilizar la CLI.
- Cómo ejecutar pruebas.
- Dónde encontrar documentación arquitectónica.

No incluir funcionalidades futuras como funcionalidades existentes.

No promocionar plugins que no existen.

No utilizar capturas de una interfaz que no estamos construyendo.

No describir North como coding agent si no es un coding agent.

No utilizar slogans que sustituyen una definición técnica.

No heredar el README de Norte Code cambiando el nombre.

## 78. ARCHITECTURE

Debe incluir:

- Modelo arquitectónico aprobado.
- Motivación.
- Vocabulario.
- Responsabilidades.
- Fronteras.
- Grafo de dependencias.
- Modelo de ejecución.
- Lifecycle.
- Estado.
- Persistencia.
- Autoridad.
- Operaciones.
- Composición.
- Inference integration.
- RAEP integration.
- ICR integration.
- CLI y daemon.
- Invariantes.
- Exclusiones.
- Decisiones rechazadas.
- Trade-offs.

Debe permitir que un nuevo agente o contribuidor entienda dónde pertenece una responsabilidad antes de escribir código.

Utiliza diagramas cuando clarifiquen dependencias o lifecycles.

Los diagramas deben representar la arquitectura real.

## 79. AGENTS.md

Es un documento normativo para agentes de desarrollo.

Debe contener:

- Identidad del proyecto.
- Principios.
- Reglas de arquitectura.
- Core boundary.
- Reglas de extensibilidad.
- Reglas de Rust.
- Restricciones de dependencias.
- Norte SDK exclusivamente crates.io.
- RAEP reference-driven.
- Integración de ICR.
- Prohibición de plugins funcionales en esta fase.
- Prohibición de clientes adicionales.
- Aislamiento comunicativo de la CLI.
- Reglas de tests.
- Reglas de documentación.
- Reglas de Git.
- Reglas de atribución.
- Reglas de PR.
- Reglas de merge.
- Limpieza de ramas.
- Qué hacer cuando se detecta un gap.
- Cómo realizar auditorías.
- Qué constituye una entrega aceptada.

Las reglas deben ser operativas y verificables.

No llenar AGENTS.md de consejos genéricos que no se aplican al repositorio.

## 80. Documentación Rust

Los tipos y traits públicos deben documentar su semántica.

Incluye, cuando corresponda:

- Invariantes.
- Preconditions.
- Postconditions.
- Errores.
- Ownership.
- Concurrencia.
- Cancelación.
- Seguridad.
- Efectos.
- Limitaciones.
- Ejemplos compilables.

No documentes únicamente lo que ya expresa el nombre de un método.

No escribas comentarios que narran cada línea.

Documenta especialmente el porqué de las decisiones no obvias.

No expongas detalles internos como contratos públicos accidentales.

## 81. Decisiones arquitectónicas

Registra decisiones importantes junto con:

- Problema.
- Alternativas.
- Evidencia.
- Decisión.
- Justificación.
- Consecuencias.
- Invariantes.
- Condiciones que justificarían revisarla.

No conviertas todos los cambios de código en ADR.

Registra las decisiones cuya pérdida de contexto pueda provocar que un agente reintroduzca un problema resuelto.

Cuando una decisión cambie, actualiza la documentación y elimina contradicciones.

---

# PARTE XVII — GIT Y GOBERNANZA

## 82. Repositorio nuevo

North comienza en un repositorio independiente.

No reutilices el historial gigantesco de Norte Code.

No hagas una copia de Norte Code seguida de un borrado masivo.

No importes sus ramas, tags o PR históricos.

No modifiques su repositorio congelado como parte de este trabajo.

Preserva la referencia histórica para consultar código, pruebas e invariantes.

Respeta licencias y atribuciones cuando reutilices fragmentos concretos.

## 83. Estrategia de ramas

Quiero una estrategia simple.

Por defecto:

- `main` es la rama autoritativa, estable e integrable.
- Las ramas de trabajo son temporales y tienen objetivos concretos.
- Los cambios se integran mediante PR pequeños y coherentes.
- Las ramas se eliminan después de integrar su contenido.

No crees `dev` automáticamente.

Si existe una razón real para mantener una rama de integración permanente, documéntala y garantiza su sincronización.

No quiero múltiples ramas permanentes que divergen durante semanas.

No quiero ramas `legacy`, `backup`, `old`, `archive`, `migration`, `pilot` o `integration` abandonadas.

Git ya conserva el historial integrado.

No utilices ramas permanentes como mecanismo de backup indiscriminado.

## 84. Higiene Git obligatoria

Antes y después de cada integración:

- Consulta ramas locales.
- Consulta ramas remotas.
- Comprueba worktrees.
- Comprueba tracking.
- Comprueba cambios sin commit.
- Comprueba ancestry.
- Comprueba commits exclusivos.
- Comprueba PR abiertos.
- Comprueba estados de CI.
- Comprueba si las ramas siguen teniendo una responsabilidad.

No basta con comprobar que una rama está marcada como merged.

Un squash merge puede preservar el cambio sin preservar ancestry.

Comprueba equivalencia de cambios cuando corresponda.

No elimines una rama que contiene trabajo exclusivo no integrado.

Si existe trabajo exclusivo, determina si debe integrarse, descartarse justificadamente o recuperarse antes de eliminar la rama.

Elimina ramas locales y remotas innecesarias después de verificar que no contienen trabajo pendiente legítimo.

Elimina worktrees temporales una vez integrados y limpios.

Ejecuta pruning de referencias obsoletas cuando corresponda.

No borres cambios del usuario ni archivos no rastreados sin verificar su naturaleza.

No elimines repositorios independientes.

No utilices `git reset --hard`, `git clean -fdx` o force push como estrategia rutinaria.

## 85. Commits

Cada commit debe representar un cambio coherente.

No quiero cientos de commits de:

- Fix.
- Fix again.
- WIP.
- Try CI.
- Fix tests.
- Temp.
- Update.
- Misc.

Utiliza mensajes claros que describan el propósito real.

No acumules commits rotos en `main`.

No fragmentes artificialmente cambios coherentes.

No mezcles refactorizaciones no relacionadas.

No hagas modificaciones masivas de formato que impidan revisar cambios semánticos.

Los commits deben permitir comprender la evolución del proyecto.

## 86. Autoría y atribución

No añadas coautorías automáticas.

No añadas identidades ficticias.

No añadas a Dot, Astra, ChatGPT, Copilot, Command Code ni otros agentes como coautores automáticamente.

No introduzcas trailers `Co-authored-by` sin autorización expresa y atribución legítima.

No falsifiques autores o committers.

Preserva las atribuciones humanas legítimas.

Verifica la identidad Git efectiva antes de realizar commits.

Si la configuración es inválida o inesperada, corrígela mediante el mecanismo autorizado y documenta el problema.

Audita mensajes de commits antes del push y merge.

No reescribas historial publicado para resolver cuestiones de atribución sin autorización específica.

AGENTS.md y CI deben reflejar esta política cuando sea apropiado.

## 87. Pull requests

Cada PR debe tener un objetivo específico.

No crear otro PR gigante de cientos de miles de líneas que mezcla arquitectura, features, migración y refactorización.

Cada PR debe explicar:

- Qué problema resuelve.
- Qué responsabilidad introduce o modifica.
- Qué diseño utiliza.
- Qué alternativas rechazó, cuando corresponda.
- Qué invariantes protege.
- Qué código elimina.
- Qué contratos cambia.
- Qué pruebas ejecutó.
- Qué documentación actualiza.
- Qué impacto tiene en dependencias.
- Qué limitaciones conserva.

Los PR deben ser suficientemente pequeños para revisión independiente.

No fuerces una división artificial que deje cambios incompletos o arquitectura temporal.

Utiliza secuencias de PR dependientes solamente cuando exista una necesidad real.

Integra frecuentemente.

## 88. Revisión de PR

Antes de merge:

1. Verifica el diff completo.
2. Comprueba que el cambio respeta la arquitectura.
3. Comprueba que no introduce mecanismos duplicados.
4. Comprueba que no amplía el scope accidentalmente.
5. Comprueba errores y condiciones negativas.
6. Comprueba seguridad y ownership.
7. Comprueba dependencias.
8. Comprueba documentación.
9. Comprueba tests.
10. Obtén revisión independiente de un subagente adecuado.
11. Corrige todos los hallazgos materiales.
12. Verifica CI sobre el commit exacto que se pretende integrar.

Las revisiones deben identificar hallazgos concretos con evidencia, no únicamente producir una aprobación ceremonial.

Si un PR recibe una corrección posterior, verifica nuevamente el candidato efectivo.

No aceptes CI verde correspondiente a un SHA anterior.

## 89. Autorización de merge

Tienes autorización para completar los merges de North de forma autónoma.

No quiero tener que realizar manualmente cada merge.

Cuando un PR cumpla sus criterios:

- Corrige hallazgos.
- Verifica el candidato exacto.
- Comprueba CI.
- Realiza el merge apropiado.
- Comprueba la rama resultante.
- Verifica que el código integrado sigue siendo funcional.
- Elimina la rama de trabajo si es seguro.
- Limpia el worktree correspondiente.
- Actualiza la documentación necesaria.

No dejes PR terminados esperando una aprobación manual del propietario por rutina.

No fuerces un merge que incumple protecciones, revisiones obligatorias o requisitos de GitHub.

La autorización se limita al proyecto North.

No implica autorización para publicar nuevas versiones de Norte SDK, RAEP, ICR o North.

No implica autorización para fusionar el PR #39 de Norte Code.

No implica autorización para reescribir ramas autoritativas de proyectos externos.

Las correcciones upstream deben mantenerse separadas y seguir su gobernanza correspondiente.

## 90. Respuesta y estado de PR

Cuando informes sobre un PR, incluye:

- Enlace.
- Objetivo.
- Commit revisado.
- Evidencia de pruebas.
- Resultado de auditoría.
- Estado de CI.
- Hallazgos corregidos.
- Limitaciones.
- Commit integrado cuando exista.
- Estado de la rama después de integración.

No confundas una rama subida con un PR aceptado.

No confundas un PR aceptado con un merge realizado.

No confundas merge con publicación.

## 91. Estado final de Git

Al terminar cada campaña coherente:

- `main` funcional.
- Cambios integrados.
- Ningún PR abandonado.
- Ninguna rama de trabajo obsoleta.
- Ningún worktree temporal innecesario.
- Ningún archivo de logs accidentalmente versionado.
- Ningún artefacto de benchmark enorme sin justificación.
- Ningún archivo secreto.
- Ninguna modificación local olvidada.
- Ningún mecanismo de compatibilidad temporal abandonado.

Reporta las excepciones reales y por qué deben permanecer.

---

# PARTE XVIII — CI, DEPENDENCIAS Y DISTRIBUCIÓN

## 92. CI desde el principio

Configura CI temprano.

No crees workflows que aparentan validar el proyecto sin ejecutar sus componentes relevantes.

Considera:

- Formatting.
- Clippy.
- Compilación.
- Tests unitarios.
- Tests de integración.
- Doc tests.
- Tests end-to-end.
- Validación de arquitectura.
- Auditoría de dependencias.
- Licencias.
- Atribución.
- Configuración.
- Instalación del binario.
- Benchmarks cuando corresponda.

Selecciona una matriz de plataformas coherente con el soporte declarado.

No introduzcas jobs redundantes.

No repitas compilaciones masivas cuando una estrategia de cache y artefactos legítima puede evitarlas.

No ocultes fallos mediante `continue-on-error` en criterios obligatorios.

No relajes warnings para conseguir un CI verde.

## 93. Enforcement arquitectónico

Cuando una frontera pueda comprobarse automáticamente, hazlo.

Por ejemplo:

- Norte SDK procede de crates.io.
- No existen dependencias Git ocultas del SDK.
- La parte comunicativa de la CLI no depende del runtime interno.
- El runtime fundamental no depende de RAEP.
- No existen clientes adicionales.
- No existen plugins funcionales.
- No existen dependencias prohibidas.
- El grafo de dependencias respeta la arquitectura.
- No se introducen coautorías automáticas.

No construyas un framework de validación gigantesco para comprobar reglas que Cargo metadata, scripts pequeños o herramientas existentes ya pueden verificar.

## 94. Dependencias

Cada dependencia debe tener una razón clara.

Evalúa:

- Responsabilidad.
- Licencia.
- Mantenimiento.
- Seguridad.
- Coste de compilación.
- Dependencias transitivas.
- Plataformas.
- Features.
- MSRV.
- Estabilidad.
- Alternativas.

No dupliques crates que resuelven el mismo problema sin justificación.

No habilites default features innecesarias.

No fijes versiones arbitrariamente antiguas.

No actualices dependencias indiscriminadamente sin revisar impacto.

El lockfile debe ser reproducible.

Define una política de actualización y auditoría.

## 95. Distribución

El producto mínimo distribuible es North con su daemon y CLI.

Verifica instalación desde un entorno limpio.

No dependas de paths absolutos de WORKSTATION.

No dependas de repositorios vecinos.

No dependas de archivos de desarrollo no versionados.

No dependas de credenciales personales para compilar.

No incluyas plugins, UI o assets innecesarios.

La preparación de distribución debe incluir documentación de licencia y dependencias según corresponda.

No publiques un release, tag de release o paquete en crates.io sin autorización específica.

Merge autónomo no significa publicación autónoma.

---

# PARTE XIX — CRITERIO FINAL DE ENTREGA

## 96. Qué significa que North esté funcional

North no está funcional porque existen crates compilables.

No está funcional porque hay cientos de tests.

No está funcional porque un ejemplo aislado ejecuta una inferencia.

No está funcional porque los subagentes afirman que completaron sus tareas.

North está mínimamente funcional cuando el usuario puede:

- Construirlo.
- Iniciar su daemon real.
- Utilizar la CLI real.
- Configurar un binding de inferencia.
- Utilizar Norte SDK desde crates.io.
- Consumir ICR efectivamente cuando corresponde.
- Ejecutar inferencia.
- Recibir resultados y streaming.
- Utilizar las operaciones disponibles mediante contratos genéricos.
- Observar y cancelar ejecuciones.
- Consultar estado autorizado.
- Recuperar el estado que el runtime garantiza.
- Reconectar sin duplicar trabajo.
- Detener el servicio correctamente.

Todo esto sin requerir plugins funcionales ni una arquitectura de agente predefinida.

## 97. Qué significa que North esté arquitectónicamente listo

Además del binario funcional, debe demostrarse:

- El core no conoce políticas particulares de agentes.
- Las primitivas son composables.
- Los traits públicos tienen responsabilidades precisas.
- Las layers no duplican mecanismos.
- El runtime funciona sin RAEP.
- RAEP es la única frontera protocolaria remota.
- La CLI comunicativa utiliza exclusivamente RAEP Client.
- Norte SDK no está duplicado.
- ICR se consume realmente.
- La autorización es efectiva.
- El lifecycle es único.
- Los mecanismos de estado son coherentes.
- Las operaciones pueden registrarse y consumirse genéricamente.
- Los consumidores de prueba pueden sustituir implementaciones.
- No se han creado plugins funcionales.
- No existen built-ins de políticas.
- No existen clientes adicionales.
- No existen caminos legacy.
- Las garantías están probadas.
- Los límites están documentados.
- Las decisiones importantes están resueltas.
- La documentación refleja la realidad.
- Git está limpio.

## 98. No-goals

Fuera del alcance de esta campaña:

- Coding agent completo.
- Agent loop oficial.
- Multiagent.
- Compaction.
- Context pruning.
- Memory.
- Skills.
- Shell.
- Edit.
- Filesystem tools.
- Browser.
- MCP.
- TODO.
- Planning.
- Fork y rewind.
- Model catalog.
- Automatic routing.
- Retry y fallback como políticas.
- Session titles.
- Plugins oficiales.
- Built-ins.
- Marketplace.
- ABI dinámica completa.
- WASM plugin host.
- Hot reload arbitrario.
- UI.
- TUI.
- GUI.
- Web client.
- Faceta.
- Clientes alternativos.
- Workflows predeterminados.
- Scheduler distribuido.
- Base de datos propia.
- Sistema operativo de agentes.

Que una funcionalidad esté fuera del alcance no significa que debas implementar preventivamente todas las primitivas que podría necesitar.

Solamente se admiten aquellas justificadas por el modelo general de North.

## 99. Informe final de campaña

Al terminar, entrega:

### Arquitectura

- Modelo final.
- Vocabulario.
- Core boundary.
- Decisiones fundamentales.
- Alternativas rechazadas.
- Trade-offs.
- Dependencias.

### Implementación

- Qué existe.
- Qué se eliminó.
- Qué contratos públicos quedaron disponibles.
- Cómo se componen.
- Cómo se utiliza el runtime embebido.
- Cómo funciona el daemon.
- Cómo funciona la CLI.

### Integraciones

- Norte SDK: versión publicada y evidencia de resolución.
- RAEP: versión o revisión efectiva y evidencia de conformidad.
- ICR: versión o revisión, integración y evidencia de consumo.

### Garantías

- Lifecycle.
- Estado.
- Persistencia.
- Autorización.
- Cancelación.
- Fencing.
- Concurrencia.
- Recovery.
- Límites.
- Continuity.
- Observabilidad.

### Evidencia

- Comandos ejecutados.
- Resultados.
- Pruebas end-to-end.
- CI.
- Benchmarks.
- Revisiones independientes.
- Commit exacto evaluado.

### Complejidad

- LOC.
- Crates.
- Dependencias.
- Superficie pública.
- Mecanismos fundamentales.
- Comparación justificada con problemas equivalentes del Norte Code anterior.

### Git

- PR integrados.
- Commit de `main`.
- Estado de CI.
- Ramas eliminadas.
- Worktrees retirados.
- Ramas pendientes justificadas.
- Estado de limpieza.

### Limitaciones

- Garantías no demostradas.
- Bloqueos externos.
- Funcionalidades excluidas.
- Decisiones pendientes genuinamente inevitables.

No ocultes fallos ni conviertas limitaciones en éxitos.

## 100. Instrucción operativa final

Comienza con los subagentes Astra de auditoría arquitectónica.

Investiga Norte SDK, RAEP, ICR y Norte Code como referencias.

Consolida el vocabulario, identifica la frontera exacta del core y cuestiona todas las abstracciones históricas.

Produce la arquitectura normativa antes del código.

Después construye North mediante incrementos verticales pequeños, coherentes, auditados e integrados.

Utiliza Rust con una disciplina extraordinaria de tipos, traits, ownership y composición.

No permitas que una decisión de implementación conveniente modifique silenciosamente la arquitectura.

No implementes políticas particulares.

No crees plugins ni built-ins.

No crees clientes adicionales.

No reproduzcas los errores de Norte Code.

No termines con un PR gigantesco que el propietario deba revisar e integrar manualmente.

Tienes autonomía para realizar los merges válidos de North, corregir sus PR y mantener Git limpio.

El resultado debe ser un runtime real, pequeño, comprensible, especializado en inferencia, genuinamente extensible y suficientemente sólido para que construir funcionalidades encima sea considerablemente más sencillo que modificar su core.

**North debe proporcionar las primitivas con las que otros construyen harnesses. No debe ser otro harness intentando convertirse en infraestructura.**
