# NORTH — ADDENDUM NORMATIVO: TYPE SYSTEM, RUST ENGINEERING, STORAGE INDEPENDENCE AND ARCHITECTURAL ENFORCEMENT

Este documento amplía y corrige el mandato fundacional anterior.

Tiene precedencia sobre cualquier disposición contradictoria del mandato anterior.

Sus restricciones son requisitos de aceptación, no recomendaciones estilísticas.

Una implementación que incumpla estas reglas no es aceptable aunque compile, funcione aparentemente y tenga CI verde.

## 101. Recuperar la disciplina de ingeniería existente

Antes de consolidar AGENTS.md de North, lee íntegramente:

- AGENTS.md de Norte SDK.
- AGENTS.md de Norte Code, incluyendo las revisiones relevantes del PR #39.
- AGENTS.md de RAEP.
- AGENTS.md de ICR.
- Sus políticas de linting.
- Sus manifiestos de workspace.
- Sus scripts de verificación.
- Sus comprobaciones arquitectónicas.
- Sus comprobaciones de calidad de código.
- Sus convenciones de documentación y generación de referencias.
- Sus políticas de atribución.

No debes copiar ciegamente estos documentos.

Debes consolidar las reglas útiles, eliminar contradicciones y adaptar sus garantías a North.

No descartes reglas de ingeniería porque estamos descartando la arquitectura de Norte Code.

Los AGENTS.md existentes representan conocimiento acumulado y deben utilizarse como referencias normativas de ingeniería.

Las reglas históricas que exigían merge manual o PR contra dev quedan sustituidas por la autorización explícita de merge autónomo y la estrategia Git establecida para North.

## 102. Corrección fundamental: storage agnostic

Queda revocada cualquier interpretación del mandato anterior según la cual North debería diseñarse alrededor de SQLite.

La independencia del almacenamiento es una decisión arquitectónica fundamental, no una mejora futura.

Norte Code ya realizó trabajo considerable para separar contratos de almacenamiento de sus implementaciones. Recupera esa lección.

North debe ser storage agnostic desde su primera arquitectura.

El runtime no puede conocer qué backend almacena su estado.

El runtime no puede depender directamente de:

- SQLite.
- PostgreSQL.
- SeaORM.
- SQLx.
- Rusqlite.
- JSONL.
- Una base de datos documental.
- Un almacenamiento en memoria concreto.
- Un filesystem como mecanismo obligatorio de persistencia.

Los backends son implementaciones sustituibles de contratos expresados mediante traits.

La composición selecciona e inyecta las implementaciones concretas.

No existe un backend privilegiado semánticamente.

No diseñes los contratos de estado a partir del esquema de una base de datos existente.

Diseña primero las invariantes y operaciones necesarias. Después determina qué implementaciones pueden satisfacerlas.

## 103. El dominio no contiene semántica de almacenamiento concreto

No basta con impedir que el core importe un crate de SQLite.

También queda prohibido introducir en los contratos fundamentales conceptos que pertenecen a una implementación de almacenamiento.

Por ejemplo:

- SQL.
- WHERE.
- ORDER BY.
- LIMIT y OFFSET como traducción directa a sintaxis SQL.
- Nombres de tablas.
- Nombres de columnas.
- SQL dialects.
- Filas de ORM.
- Database connections.
- Connection pools.
- Transaction handles de bibliotecas particulares.
- SQLite pragmas.
- Esquemas físicos.
- JSONL offsets.
- Rutas de archivos que representan records.
- Índices internos de un backend.

El dominio puede conocer una consulta tipada, un límite de resultados, una revisión, una operación atómica o un orden semántico.

No debe conocer cómo una implementación realiza esas operaciones.

En particular, no reproduzcas el patrón de RequestQuerySql dentro del core de Norte Code.

El adapter de almacenamiento traduce los contratos del dominio a su representación física.

No introduzcas una API de SQL genérico para aparentar independencia.

## 104. Contratos de almacenamiento orientados a invariantes

Investiga los contratos ya existentes en Norte Code, pero no copies su modelo conversacional.

Estudia especialmente:

- Store.
- Commit.
- SessionDirectory.
- RequestLedger.
- EffectLog.
- BlobStore.
- Los backends existentes.
- Las suites de conformidad.
- Las pruebas de concurrencia.
- Las validaciones de integridad.
- La recuperación de escrituras incompletas.
- Los mecanismos de ownership.
- Las operaciones CAS.
- Los casos de crash recovery.
- Las consultas eficientes y acotadas.

Extrae garantías, no entidades históricas.

North no necesita heredar Session, Node, Turn o ConversationGraph para aprovechar las lecciones de esos contratos.

Un trait de almacenamiento debe expresar exactamente las garantías que necesita su consumidor.

No construyas un trait universal de base de datos.

No introduzcas CRUD genérico que permita eludir invariantes.

No expongas un repositorio mutable sin restricciones a una extensión.

No obligues a los backends a implementar operaciones que North no utiliza.

No sacrifiques atomicidad por subdividir excesivamente los traits.

Cuando una invariante abarque varias mutaciones, el contrato debe permitir que ocurran bajo la garantía atómica necesaria.

No simules una transacción mediante varias llamadas independientes.

Si una implementación no puede ofrecer una garantía requerida, no puede presentarse como implementación compatible de ese contrato.

## 105. Composición de backends

La selección de backends corresponde al composition root.

Evita un enum cerrado como fundamento de la arquitectura:

```rust
enum Storage {
    Sqlite(SqliteStore),
    Memory(MemoryStore),
    Jsonl(JsonlStore),
}
```

Un consumidor externo debe poder introducir una implementación legítima sin modificar un enum, dispatcher o registry central.

Utiliza traits abiertos cuando corresponda.

Una configuración concreta de distribución puede ofrecer una selección finita de backends conocidos. Esa selección pertenece a la composición, no a la API fundamental.

El adapter que utiliza RAEP debe reutilizar los contratos de journal que RAEP proporciona.

No diseñes una base de datos universal que absorba también el journal protocolario.

Cuando una misma implementación física pueda servir varios contratos, puede hacerlo. Pero debe conservar las fronteras y garantías de cada uno.

## 106. Conformidad de almacenamiento

Crea suites reutilizables de conformidad para los contratos de almacenamiento realmente aprobados.

Deben ejercitarse mediante sus traits públicos.

No compruebes internals específicos de SQLite para afirmar que el runtime es storage agnostic.

Valida las garantías compartidas:

- Lecturas y escrituras.
- Atomicidad.
- Conflictos.
- CAS.
- Ownership.
- Integridad.
- Concurrencia.
- Límites.
- Comportamiento ante errores.
- Semántica de ausencia.
- Recuperación cuando el contrato la prometa.
- Preservación del estado previo ante una operación rechazada.

Demuestra que el mismo runtime funciona con implementaciones sustituibles sin modificar su lógica.

Una implementación pequeña en memoria puede servir como fixture de conformidad.

No debe presentarse como backend durable.

No es necesario construir tres backends de producción por paridad histórica.

Seleccionar una implementación durable inicial es una decisión de composición. No autoriza a condicionar el dominio a ella.

## 107. Type safety absoluta para valores de dominio

Esta regla debe considerarse una de las principales características de North.

Ningún valor con identidad, semántica, unidad, alcance, restricciones o invariantes de dominio puede circular como un primitivo indiferenciado.

Esto incluye valores representados físicamente mediante:

- String.
- str.
- Uuid.
- u64.
- usize.
- Bytes.
- Vec.
- Números.
- Booleanos.

La representación interna de un identificador puede ser String, Uuid, un entero o cualquier representación adecuada.

Pero el identificador debe tener un tipo específico.

No quiero APIs como:

```rust
fn execute(id: &str, operation: String, scope: String)
```

Ni:

```rust
struct Execution {
    id: String,
    owner: String,
    status: String,
    revision: u64,
}
```

Los valores deben utilizar tipos semánticos.

Ejemplo conceptual:

```rust
struct Execution {
    id: ExecutionId,
    owner: PrincipalId,
    lifecycle: ExecutionLifecycle,
    revision: Revision,
}
```

Los nombres anteriores son ilustrativos; no autorizan automáticamente la existencia de esas entidades.

## 108. Identificadores abiertos no significa strings

Esta distinción es fundamental para la extensibilidad.

Los conjuntos cerrados utilizan enums.

Los nombres extensibles utilizan identificadores abiertos y validados.

Los nombres abiertos nunca justifican utilizar String directamente como identificador del dominio.

Ejemplo conceptual:

```rust
pub struct OperationId(String);
```

La representación es privada.

La construcción debe establecer las invariantes apropiadas.

El tipo debe proporcionar únicamente las conversiones y operaciones legítimas.

No utilices:

```rust
type ExecutionId = String;
type PrincipalId = String;
```

Un alias no proporciona separación nominal.

El compilador debe impedir utilizar accidentalmente un PrincipalId donde se espera un ExecutionId.

No permitas que los IDs se intercambien accidentalmente mediante conversiones implícitas entre dominios.

No utilices una única estructura Id para todas las entidades si eso elimina separación semántica.

Cuando Norte SDK, RAEP o ICR ya posean el identificador exacto que necesitamos, reutilízalo.

No crees wrappers adicionales alrededor de tipos upstream solamente para cambiarles el nombre.

Cuando el concepto sea genuinamente distinto, utiliza un tipo propio y un mapping explícito en la frontera.

## 109. No usar String como alternativa a diseñar el dominio

Prohibiciones:

- IDs como String o &str.
- Estados como String.
- Categorías cerradas como String.
- Discriminadores como String.
- Permisos como String indiferenciado.
- Model identifiers como String cuando existe un tipo upstream adecuado.
- Operation names sin tipo.
- Identificadores de recursos sin tipo.
- Errores como String.
- Campos de configuración semánticos como String cuando pueden modelarse.
- Paths como String.
- URLs como String.
- Duraciones como String.
- Cantidades con unidades como números indiferenciados.
- Metadata keys de dominio conocidas como String.
- Resultados representados mediante nombres mágicos.
- Dispatch comparando nombres hardcodeados.

String y &str son legítimos para contenido textual abierto, presentación y entradas todavía no parseadas en una frontera.

Ejemplos:

- Texto libre.
- Descripciones.
- Contenido de mensajes.
- Argumentos crudos recibidos por una CLI antes de parsearlos.
- Una representación textual producida por Display.
- Datos que una especificación externa exige representar textualmente.

La excepción de contenido textual no aplica a identidad ni a semántica estructurada.

No prohíbas String mediante un grep indiscriminado. Impide su utilización semánticamente incorrecta.

## 110. Newtypes y validación

Utiliza newtypes cuando exista:

- Separación nominal.
- Invariante.
- Unidad.
- Identidad.
- Semántica diferente.
- Restricción de construcción.
- Necesidad de evitar confusión accidental.

No conviertas todos los enteros o booleanos triviales en wrappers ceremoniales.

Sin embargo, todos los identificadores de dominio deben estar tipados.

La validación debe ocurrir al construir el tipo.

Utiliza, según corresponda:

- FromStr.
- TryFrom.
- Constructores checked.
- NonZero.
- Tipos de dominio upstream.
- Representaciones privadas.

No permitas constructores o deserializadores que eviten las invariantes.

No expongas campos públicos cuando ello permita crear valores inválidos.

No derives Deserialize sobre un newtype validado si esa implementación acepta valores que su constructor rechaza.

La deserialización debe preservar exactamente las mismas invariantes de construcción.

No implementes Default cuando no exista un valor predeterminado semánticamente válido.

No implementes From para una conversión fallible.

## 111. Parse, don't validate

Los datos externos se parsean una vez al entrar en su frontera autoritativa.

Después, el código opera sobre tipos válidos.

No repitas la validación sintáctica de un identificador en diez capas.

No pases strings crudos por el sistema con la esperanza de validarlos posteriormente.

Distingue:

- Validación estructural al construir un valor.
- Preconditions dinámicas.
- Autorización vigente.
- Consistencia con estado externo.

Parse, don't validate no significa comprobar permisos una vez y asumirlos válidos indefinidamente.

Un identificador validado conserva su forma.

Una autorización puede expirar o revocarse.

No confundas esas garantías.

## 112. Eliminar boolean blindness

No permitas parámetros booleanos que seleccionen políticas o comportamientos.

Ejemplo prohibido:

```rust
fn invoke(operation: OperationId, force: bool, detached: bool)
```

Si los comportamientos son distintos, utiliza:

- Un enum semántico.
- Una estructura de opciones tipada.
- Métodos diferentes cuando expresen operaciones realmente diferentes.

Los booleanos que representan hechos binarios genuinos son válidos.

Pero no utilices una colección de flags para construir una máquina de estados implícita.

Tampoco utilices Options coordinados manualmente cuando sus combinaciones inválidas pueden eliminarse mediante enums con datos.

## 113. Estados inválidos deben ser irrepresentables

Prioriza enums con datos, tipos de construcción restringida y ownership.

No utilices estructuras que permitan combinaciones como:

- Una ejecución finalizada sin resultado terminal.
- Una ejecución pendiente con timestamp de finalización.
- Una interacción consumida que sigue aceptando respuestas.
- Un resultado exitoso con un error obligatorio.
- Una revisión sin identidad cuando su contrato exige identidad.

Utiliza typestate cuando realmente elimine complejidad o permita demostrar una transición.

No conviertas todo el runtime en una combinación gigantesca de parámetros de typestate.

Cuando los estados sean dinámicos o persistentes, un enum exhaustivo suele ser apropiado.

Toda transición debe tener un propietario y una única implementación autoritativa.

## 114. Enums cerrados frente a interfaces abiertas

No confundas type safety con cerrar todas las extensiones mediante enums.

Un conjunto finito de estados del runtime puede utilizar un enum.

Un conjunto extensible de operaciones, implementaciones o estrategias requiere contratos abiertos.

No introduzcas:

- Enum de proveedores.
- Enum universal de tipos de extensiones.
- Enum de implementaciones de almacenamiento en el core.
- Enum de todas las operaciones que North podrá ejecutar.
- Enum de todas las estrategias futuras.
- Dispatcher central que deba modificarse para introducir una nueva implementación.

Utiliza traits para la extensibilidad legítima y enums para semántica cerrada.

Una futura extensión no debe necesitar modificar un enum fundamental solamente para existir.

## 115. Exhaustividad

Los matches de estados de dominio propios deben ser exhaustivos.

Evita catch-all con `_` que silenciosamente acepten nuevos estados.

Cuando se añade un estado, el compilador debe ayudar a encontrar todos los consumidores afectados.

Utiliza non_exhaustive únicamente cuando una frontera pública realmente necesita esa política de evolución.

No lo añadas por defecto.

No confundas un enum extensible de protocolo externo con una máquina de estados cerrada del dominio.

Para datos externos abiertos, conserva y representa honestamente los valores desconocidos conforme a su contrato.

Un valor desconocido nunca implica autorización.

## 116. JSON no es un modelo de dominio

Elimina cualquier margen interpretativo del mandato anterior.

Está prohibido utilizar como representación canónica de semántica conocida:

- serde_json::Value.
- json!.
- Map<String, Value>.
- HashMap<String, String>.
- BTreeMap<String, Value>.
- Objetos JSON dinámicos.
- Metadata arbitraria.
- Payloads que contienen otro protocolo serializado sin necesidad.

No utilices mapas de metadata como escape para evitar diseñar tipos.

No crees una estructura central con un campo metadata para que cada futuro consumidor introduzca cualquier cosa.

Si existe una necesidad real de datos externos abiertos, establece:

- Propietario.
- Namespace.
- Identidad tipada.
- Contrato.
- Límites.
- Validación.
- Versionado cuando corresponda.
- Autoridad.
- Comportamiento ante incompatibilidad.

No construyas un sistema genérico de metadata extensible preventivamente.

Los únicos usos legítimos de JSON dinámico son fronteras genuinamente abiertas o contratos externos que lo requieran.

Incluso entonces, mantén JSON confinado a su frontera.

Los datos de Norte SDK, RAEP e ICR deben conservar sus tipos existentes cuando ya representan la semántica necesaria.

## 117. Serde y esquemas

Serde no es una dependencia conceptual del dominio.

No derives Serialize y Deserialize por defecto.

Una estructura debe serializarse porque participa en una frontera real de intercambio, persistencia o configuración.

Cuando un tipo de dominio también sea una representación serializable apropiada, no crees una copia DTO artificial solamente para satisfacer una regla de capas.

Cuando las representaciones difieran semánticamente, utiliza una proyección tipada.

No introduzcas una cadena de cinco estructuras equivalentes:

Domain → DTO → InternalDTO → AdapterDTO → WireDTO.

Cada representación debe justificar su diferencia.

Utiliza schemars cuando exista una frontera JSON real que requiera esquemas.

No añadas serde a un tipo solamente para generar documentación.

La generación de un schema no equivale a validación.

Los payloads externos dinámicos deben validarse contra su contrato real, con límites y sin resolver referencias remotas arbitrarias.

## 118. Traits: contratos abiertos, no interfaces ceremoniales

Antes de crear un trait:

- Busca contratos existentes.
- Identifica su propietario.
- Identifica sus consumidores.
- Demuestra qué comportamiento sustituible representa.
- Define sus invariantes.
- Define los efectos permitidos.
- Define su semántica de errores.
- Define sus restricciones de concurrencia.
- Define si necesita despacho estático o dinámico.

No crees un trait por cada estructura.

No crees un trait llamado Repository, Manager, Service, Provider, Handler o Context sin semántica concreta.

No utilices un trait gigante como contenedor de todo el runtime.

No concedas un handle completo al runtime cuando el consumidor solamente necesita una capacidad limitada.

Prefiere capability interfaces estrechas.

Un consumidor debe recibir la autoridad necesaria, no la totalidad de la infraestructura.

Utiliza traits abiertos donde terceros deban poder implementar contratos.

Utiliza sealed traits donde una implementación externa pudiera violar invariantes fundamentales que el runtime debe controlar.

## 119. Generics, associated types y dynamic dispatch

Preferencia general:

- Static dispatch cuando las implementaciones son conocidas y simplifica el diseño.
- Associated types cuando un contrato tiene tipos determinados por su implementación.
- Dynamic dispatch en fronteras heterogéneas o seleccionadas en runtime.
- Enums cuando la semántica es realmente cerrada.
- Estructuras concretas cuando no existe una necesidad de abstracción.

No impongas generics a todas las capas.

No permitas que una decisión de backend propague veinte parámetros genéricos por el workspace.

No utilices Box, Arc, dyn o type erasure automáticamente.

No introduzcas un segundo sistema de async traits.

Verifica object safety y las restricciones de futures antes de aprobar un contrato async público.

Reutiliza abstracciones de futures ya existentes en las dependencias cuando correspondan exactamente a su frontera.

No escribas adaptadores genéricos que únicamente compensan otro diseño genérico deficiente.

## 120. Macros

Utiliza macros para eliminar repetición real de:

- Newtypes.
- Validación sincronizada.
- Implementaciones mecánicas de traits.
- Mapping entre discriminadores y representaciones.
- Declaraciones de contratos.
- Generación de metadata derivable.

Una macro que sustituye código repetitivo y conserva claridad es preferible al copy-paste.

Pero no construyas un framework de macros propio sin necesidad.

Las macros no deben:

- Ocultar mutaciones.
- Ocultar autoridad.
- Ocultar allocations importantes.
- Evaluar expresiones varias veces accidentalmente.
- Deteriorar diagnósticos.
- Generar APIs innecesariamente grandes.
- Encubrir duplicaciones semánticas.

Utiliza macro_rules! y derives existentes antes de crear un proc-macro crate.

Toda macro pública debe documentarse y disponer de ejemplos verificables.

## 121. Single source of truth

Cada concepto tiene exactamente un propietario semántico.

Cada invariante tiene una implementación autoritativa.

Cada recurso mutable tiene una autoridad de mutación.

Cada lifecycle tiene un propietario de transiciones.

Cada constante tiene un origen.

Cada mapping tiene una definición.

No dupliques:

- Tipos.
- Enums.
- Constantes.
- Config keys.
- Error categories.
- Capability definitions.
- State transitions.
- Validation logic.
- Registry declarations.
- Protocol mappings.
- Documentación derivable.

Antes de crear cualquier struct, enum, trait, función, constante, macro, schema, registry, crate o lifecycle:

1. Busca en el workspace.
2. Busca en las dependencias relevantes.
3. Identifica si existe un propietario.
4. Reutiliza, corrige o generaliza la implementación existente.
5. Crea una nueva abstracción únicamente si representa una diferencia semántica real.

Cada subagente debe poder mostrar qué buscó antes de introducir un contrato público.

No introduzcas una segunda abstracción porque modificar la primera requiere coordinación.

## 122. No duplicación por conveniencia de dependencias

Si reutilizar un tipo legítimo resulta incómodo por la estructura de dependencias, investiga la frontera.

No copies el tipo para evitar resolver el problema.

No crees un crate north-types como dumping ground preventivo.

Los tipos pertenecen al dominio que posee su semántica.

La reutilización debe respetar las fronteras, no convertirse en una dependencia circular.

Una proyección protocolaria o persistente puede diferir del tipo autoritativo cuando existe una razón real.

No debe convertirse en una segunda fuente de verdad.

## 123. Errores tipados y preservación de causas

Prohibidos como errores fundamentales de bibliotecas:

```rust
Result<T, String>
Result<T, Box<dyn std::error::Error>>
```

No utilices un error global con cientos de variantes no relacionadas.

Cada dominio tiene un contrato de error apropiado.

Preserva las causas tipadas y las categorías que permiten actuar correctamente.

No conviertas un error de persistencia en:

```rust
Error::Failure(error.to_string())
```

No conviertas un error de autoridad en un error de transporte.

No conviertas un resultado indeterminado en fallo ordinario.

No conviertas unsupported en éxito vacío.

No utilices mensajes textuales para que los consumidores deduzcan qué ocurrió.

Un mensaje textual puede acompañar un error tipado.

El borrado de tipos de error solamente es legítimo en una frontera realmente heterogénea o de presentación y no debe destruir categorías que el consumidor necesita.

Las causas deben preservarse conforme al contrato de errores de Rust.

Registra un error donde se maneja, no en cada capa por la que pasa.

## 124. Panic-free Rust

Esta sección sustituye cualquier excepción genérica del mandato anterior relacionada con panics por invariantes internas.

El código de producción debe ser panic-free por diseño.

Prohibidos en producción:

- unwrap.
- expect.
- panic!.
- unreachable!.
- todo!.
- unimplemented!.
- assert!.
- assert_eq!.
- assert_ne!.
- Indexación que puede salir de rango.
- Slicing que puede fallar.
- Aritmética sin garantías explícitas.
- Conversiones numéricas silenciosamente truncadas.
- División potencial por cero.
- Restas temporales susceptibles de underflow.
- Bloqueos o préstamos dinámicos que pueden causar panic.

No justifiques expect diciendo que un estado no puede ocurrir.

Expresa esa invariante en el sistema de tipos o devuelve un error tipado.

Utiliza:

- get.
- first.
- split_first.
- Checked arithmetic.
- NonZero.
- TryFrom.
- let-else.
- Result.
- Option.
- Representaciones privadas.
- Estados explícitos.

debug_assert! queda limitado a invariantes internas que no pueden ser violadas por entrada externa.

No debe constituir el mecanismo real de seguridad o validación.

Las pruebas pueden utilizar assertions y las excepciones de lint específicamente configuradas para tests.

No relajes la política de producción para facilitar las pruebas.

## 125. Aritmética y monotonía

No reemplaces toda aritmética peligrosa por saturating_add.

La saturación no siempre preserva la semántica.

Identidades, revisiones, secuencias, fencing tokens, generations y cursores monotónicos deben manejar agotamiento explícitamente.

Si una revisión alcanza su máximo, una transición posterior debe rechazarse o seguir un mecanismo de renovación formalmente definido.

Nunca produzcas silenciosamente el mismo valor para dos transiciones que deben ser distinguibles.

Utiliza checked arithmetic cuando el desbordamiento representa una violación o agotamiento.

Utiliza saturación únicamente cuando la semántica realmente permite saturar.

Utiliza wrapping únicamente cuando el contrato define una representación modular.

No intercambies estos mecanismos por conveniencia de Clippy.

## 126. Unidades y tiempo

Utiliza tipos apropiados para:

- Duraciones.
- Instantes.
- Timestamps.
- Deadlines.
- Bytes.
- Límites de items.
- Revisiones.
- Cantidades monetarias.
- Tokens.
- Contadores.

No utilices unidades implícitas en valores numéricos.

No mezcles reloj monotónico con reloj de pared.

No implementes sleeps y timestamps hardcodeados como fundamento de tests de lifecycle.

Cuando el tiempo sea una dependencia semántica, utiliza una frontera pequeña que permita pruebas deterministas.

No crees una abstracción global de reloj si solamente una responsabilidad necesita inyectarla.

## 127. Ownership y borrowing

No uses clone para silenciar el borrow checker.

No uses Arc indiscriminadamente.

No uses Arc<Mutex<_>> como arquitectura predeterminada.

No utilices interior mutability para evitar pensar en ownership.

Prefiere:

- Borrowing.
- Ownership transfer.
- Mutabilidad localizada.
- Cow cuando exista una combinación real de datos prestados y poseídos.
- Arc cuando exista ownership compartido legítimo.
- Message passing acotado cuando represente una frontera real de concurrencia.

Una clone de un identificador pequeño no es equivalente a clonar un historial completo.

Revisa el coste semántico y físico.

No exijas Clone, Default, Debug, Copy, Send o Sync si el contrato no los necesita.

No implementes Clone para un token de autoridad consumible.

## 128. Async y concurrencia

No escribas funciones async si no existe una razón real de suspensión o concurrencia.

No permitas I/O bloqueante dentro del executor asíncrono sin un mecanismo apropiado.

No mantengas locks globales durante await.

Los guards que protegen secciones críticas deben tener un alcance pequeño y verificable.

Una frontera especializada de sincronización asíncrona que requiera mantener una reserva lógica debe documentar por qué es necesaria y demostrar ausencia de bloqueo global; no constituye una excepción automática.

No uses task::spawn como mecanismo para resolver cualquier problema de borrowing o lifecycle.

Cada tarea debe tener:

- Ownership.
- Propósito.
- Límites.
- Cancelación.
- Observación de resultado.
- Shutdown.

No permitas tareas detached cuyo resultado sea imposible de observar.

No crees channels ilimitados.

No permitas backpressure accidental que bloquee el lifecycle fundamental.

## 129. Unsafe

El workspace debe declarar una política de unsafe_code deny como mínimo.

En esta campaña inicial no hay una necesidad aprobada de unsafe propio.

No introducir unsafe para implementar un plugin ABI, FFI o mecanismo de carga dinámica, porque esas funcionalidades están fuera de alcance.

Una futura excepción requiere:

- Necesidad demostrada.
- Ausencia de alternativa segura razonable.
- ADR.
- Aislamiento mínimo.
- SAFETY documentation.
- Safe wrapper.
- Verificación independiente.
- Pruebas apropiadas.

No añadas unsafe para resolver problemas del borrow checker.

## 130. Resource bounds completos

Recupera las reglas de RAEP acerca de límites.

Toda entrada externamente controlada debe tener un presupuesto real de recursos acorde a su semántica.

Considera:

- Bytes.
- Items.
- Profundidad.
- Traversal.
- CPU work.
- Concurrencia.
- Queue depth.
- Deadline.
- Lifetime.
- Retención.
- Fanout.
- Memoria.
- Almacenamiento.

Un page limit no limita necesariamente el traversal.

Un límite de items no limita necesariamente los bytes.

Un frame limit no limita necesariamente la suma de frames.

Un timeout no garantiza cancelación de un efecto externo.

Una capacidad de streaming no justifica mantener todas las partes en memoria.

Un límite debe imponerse donde realmente restringe el recurso correspondiente.

No diseñes límites que solamente aparecen en configuración y no se aplican.

## 131. Organización del código

Organiza por dominio y ownership.

Evita dumping grounds como:

- utils.rs
- helpers.rs
- common.rs
- misc.rs
- models.rs
- types.rs
- managers.rs

Estos nombres no están prohibidos por una cuestión estética: deben rechazarse cuando esconden múltiples responsabilidades sin propietario claro.

Utiliza nombres semánticamente precisos.

No construyas módulos mediante agrupaciones arbitrarias de tipos, funciones y errores pertenecientes a dominios diferentes.

Cada módulo debe tener una razón para existir.

No crees módulos de forwarding para aparentar organización.

No expongas APIs internas mediante glob reexports indiscriminados.

## 132. Tamaño y complejidad

Adopta desde el primer commit los umbrales históricos:

- Aproximadamente 300 líneas físicas por archivo Rust.
- Aproximadamente 40 líneas por función.

Deben funcionar como umbrales de revisión obligatoria, no como incentivos para dividir código artificialmente.

El source quality gate debe detectar archivos sobredimensionados.

Un algoritmo cohesivo puede justificar una excepción específica.

La excepción debe incluir:

- Archivo.
- Límite.
- Responsabilidad.
- Justificación.
- Revisión independiente.

No crear listas permanentes de excepciones crecientes.

No heredar una baseline de deuda de Norte Code.

Si un archivo vuelve a cumplir el umbral, elimina su excepción.

No ocultes complejidad en macros gigantes, código generado o funciones auxiliares sin responsabilidad.

No dividas una función en diez wrappers para satisfacer una cifra.

## 133. Duplicación y abstracción

Aplica DRY, KISS, YAGNI, SOLID, Law of Demeter, separación de responsabilidades y composición.

Pero aplica estos principios mediante semántica, no mecánicamente.

Dos bloques parecidos no necesariamente representan el mismo concepto.

Dos implementaciones con sintaxis diferente pueden duplicar exactamente la misma regla.

La revisión debe buscar duplicación semántica, no solamente duplicación textual.

Utiliza herramientas de detección de clones donde sean útiles.

Complementa sus resultados con revisión independiente.

Cuando exista una responsabilidad compartida:

- Extrae una función si es suficiente.
- Utiliza un trait si representa comportamiento sustituible.
- Utiliza generics si la diferencia está en los tipos.
- Utiliza un macro si la repetición es mecánica.
- Utiliza composición si las responsabilidades son independientes.

No introduzcas un framework para eliminar dos líneas repetidas.

No toleres cientos de líneas copiadas porque extraerlas requiere modificar varias fronteras.

## 134. API Rust disciplinada

Sigue las Rust API Guidelines.

- as_* para borrowing barato.
- to_* para conversión que puede requerir copia.
- into_* para consumo.
- new y try_new cuando corresponda.
- From y TryFrom para conversiones apropiadas.
- iter, iter_mut e into_iter.
- Private fields cuando existan invariantes.
- pub(crate) antes de pub.
- #[must_use] en resultados o valores cuya omisión sea semánticamente relevante.

No utilices get_* por defecto.

No crees builders para estructuras pequeñas.

No crees constructores equivalentes con nombres diferentes.

No utilices setters que permitan violar invariantes.

No amplíes visibilidad para facilitar tests.

No devuelvas una estructura mutable completa cuando el consumidor necesita una proyección limitada.

Toda API pública debe justificar su consumidor y su estabilidad prevista.

## 135. Configuración

La configuración se parsea y valida mediante tipos específicos.

No leer variables de entorno arbitrariamente desde el core.

No consultar archivos de configuración en mitad de una operación.

No distribuir defaults y nombres de config keys entre múltiples módulos.

No permitir que la configuración invente soporte que la composición no proporciona.

La composición determina qué implementaciones y capacidades existen.

La configuración puede seleccionar, parametrizar y restringir ese soporte.

No puede convertir una funcionalidad inexistente en una funcionalidad soportada.

Las credenciales deben utilizar tipos con Debug redactado.

No derives Debug indiscriminadamente sobre estructuras con secretos.

## 136. Documentación generada desde el código

Todo hecho derivable del código debe generarse desde su propietario.

No mantener manualmente tablas de:

- CLI commands.
- CLI flags.
- Configuration keys.
- Environment variables.
- Enum variants.
- Error codes.
- Feature flags.
- Supported formats.
- Operation descriptors.
- Schemas.
- Version numbers.
- Límites predeterminados.

Utiliza las capacidades existentes de Clap, Serde, schemars, derives o pequeños scripts de generación.

No inventes un generador general de documentación.

No dupliques declaraciones Rust en Python, Markdown o TOML cuando pueden derivarse.

El código normativo genera la referencia.

CI debe regenerar los artefactos y rechazar drift.

Los documentos manuales explican semántica, arquitectura, decisiones y límites.

## 137. Rustdoc y comentarios

Documentación obligatoria para:

- Crates.
- Módulos.
- Traits públicos.
- Structs públicos.
- Enums públicos.
- Métodos públicos.
- Funciones públicas.
- Constantes públicas.
- Macros públicas.
- Campos y variantes públicos cuando corresponda.

Utiliza documentación de módulo mediante //!.

Utiliza /// para contratos públicos.

Documenta:

- Semántica.
- Ownership.
- Preconditions.
- Resultados.
- Errors.
- Units.
- Concurrencia.
- Cancelación.
- Seguridad.
- Límites.
- Recovery cuando corresponda.

Los comentarios explican el porqué, no narran el código.

No introducir comentarios históricos como:

- Previously.
- Now uses.
- Changed from.
- Fixed.
- Added.
- Removed.
- Refactored.
- Legacy implementation.
- TODO remove old.

La historia pertenece a Git y las decisiones arquitectónicas, no a comentarios de producción.

## 138. Tests pequeños y discriminantes

No generar cientos de tests triviales.

No probar getters, derives o constructores sin comportamiento relevante.

No probar aquello que el sistema de tipos ya demuestra.

Utiliza:

- Tests de dominio.
- Tests de contratos.
- Tests negativos.
- Property tests cuando realmente protegen invariantes.
- Compile-fail tests cuando demuestran restricciones de tipos importantes.
- Pruebas deterministas de carreras.
- Fault injection.
- Conformidad.
- Integración real.
- End-to-end.

Los tests unitarios pertenecen normalmente al módulo correspondiente bajo cfg(test).

Las suites grandes pueden organizarse por dominio cuando exista una razón real.

Los tests de integración deben ejercitar contratos públicos.

No amplíes APIs de producción solamente para inspeccionar internals desde tests.

No dupliques fixtures.

No utilices sleep como sustituto de sincronización determinista.

No escribas un test que reproduce la implementación como su propio oracle.

## 139. Compile-time architectural verification

Cuando una garantía puede expresarse en el sistema de tipos, prefiérelo a comprobarla en runtime.

Ejemplos de propiedades que deben investigarse:

- Imposibilidad de confundir IDs.
- Imposibilidad de construir un identificador inválido mediante una API segura.
- Imposibilidad de clonar una admisión consumible.
- Imposibilidad de mutar estado sin utilizar su contrato legítimo.
- Imposibilidad de construir combinaciones inválidas de lifecycle.
- Imposibilidad de acceder a una implementación concreta desde una frontera agnóstica.

Añade compile-fail tests únicamente para las propiedades arquitectónicas materiales que merecen protección explícita.

No construyas un framework de pruebas de compilación por cada newtype.

## 140. Enforcement Rust obligatorio

El workspace debe centralizar su política de lints.

Como baseline, recupera las políticas estrictas de Norte y RAEP:

```toml
[workspace.lints.rust]
unsafe_code = "deny"
missing_docs = "deny"

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
pedantic = { level = "warn", priority = -1 }

unwrap_used = "deny"
expect_used = "deny"
panic = "deny"
todo = "deny"
unimplemented = "deny"
unreachable = "deny"
indexing_slicing = "deny"
arithmetic_side_effects = "deny"
```

Todos los crates deben heredar:

```toml
[lints]
workspace = true
```

Verifica los lints disponibles para el toolchain elegido.

Añade enforcement adicional, cuando sea apropiado y verificable, para:

- Debug statements.
- Casting peligroso.
- Locks mantenidos durante await.
- Futures descartadas.
- Resultados ignorados.
- Colecciones o tareas sin límites.
- Ausencia de documentación.
- Métodos y tipos innecesariamente públicos.
- Código muerto.
- Dependencias sin uso.

No asumas que Clippy puede detectar automáticamente todas las violaciones semánticas.

Complementa el linting con comprobaciones estructurales y revisión.

No habilites indiscriminadamente todos los lints existentes si generan contradicciones o incentivan código peor.

La política debe ser estricta, deliberada y reproducible.

## 141. Excepciones de lint

Está prohibido resolver un fallo añadiendo:

- allow generalizado.
- allow a nivel de crate.
- cfg artificial.
- Feature flags para excluir código roto.
- Tests ignorados.
- Cambios de CI para ocultar fallos.
- Eliminación de assertions relevantes.
- Aumento arbitrario de deadlines.
- Relajación del nivel de lint.
- Conversión de un error en warning.

Una excepción genuina debe ser:

- Local.
- Mínima.
- Específica.
- Documentada.
- Justificada.
- Revisada.

Los lints que correspondan a garantías fundamentales no deben recibir excepciones de conveniencia.

Mantén las excepciones de tests confinadas a las configuraciones destinadas a tests.

No construyas una cultura de suppressions.

## 142. Architectural enforcement mediante Cargo metadata

Crea comprobaciones automatizadas del grafo de dependencias.

No basta inspeccionar visualmente Cargo.toml.

Considera:

- Dependencias directas.
- Dependencias transitivas.
- Aliases.
- Workspace inheritance.
- Target-specific dependencies.
- Features.
- Build dependencies.
- Dev dependencies.
- Paquetes renombrados.
- Múltiples versiones.
- Patches.
- Reemplazos de fuentes.
- Configuraciones de Cargo.

Distingue correctamente dependencias de producción y fixtures de desarrollo.

Verifica especialmente:

- Core sin dependencias concretas de almacenamiento.
- Core sin dependencia de RAEP.
- Core sin dependencia de CLI.
- Core sin dependencia del daemon.
- CLI comunicativa sin dependencia directa ni transitiva del runtime interno.
- CLI comunicativa utilizando RAEP Client.
- Adapters implementando contratos, no convirtiéndose en propietarios del dominio.
- Ausencia de clientes adicionales.
- Ausencia de plugins funcionales.
- Ausencia de built-ins.
- Norte SDK procedente de crates.io.

No permitas que un dependency alias o feature oculte una violación.

## 143. Verificación de Norte SDK e ICR en el grafo efectivo

La integración de ICR no puede introducir indirectamente versiones Git de Norte SDK incompatibles con las dependencias de crates.io utilizadas por North.

Verifica el grafo resuelto completo.

No basta con que el Cargo.toml principal de North utilice crates.io.

Comprueba:

- Identidad de paquetes.
- Source.
- Versiones.
- Tipos compartidos.
- Dependencias transitivas de ICR.
- Dependencias duplicadas.
- Compatibilidad de contratos.
- Patches y overrides.

No utilices serialization roundtrips para convertir tipos idénticos provenientes de dos resoluciones incompatibles del mismo SDK.

Si existe un conflicto upstream, resuélvelo en su frontera legítima.

No lo escondas mediante un nuevo conjunto de tipos duplicados en North.

ICR debe utilizarse realmente, pero no comprometer la política obligatoria de consumo de Norte SDK desde crates.io.

## 144. Enforcement de independencia semántica

El dependency graph no detecta todas las violaciones.

Además, revisa que los contratos fundamentales no contengan conceptos propios de implementaciones concretas.

Especialmente:

- SQL en contratos de estado.
- Frames de RAEP dentro del runtime.
- DTOs de proveedores dentro del dominio.
- Políticas de agentes dentro de primitivas.
- Identidades particulares de extensiones.
- Campos reservados para compaction, summary o multiagent.
- IDs de modelos o proveedores hardcodeados.
- Tipos de transporte dentro de la lógica de ejecución.
- Configuración de backend dentro de operaciones fundamentales.
- Errores específicos de implementaciones filtrados como semántica del core.

Estas comprobaciones deben combinar análisis estructural, revisión de APIs públicas y revisión independiente.

No conviertas una búsqueda textual superficial en una garantía que no proporciona.

## 145. Un único sistema de verificación

Establece un comando autoritativo para verificar North.

Por ejemplo, scripts/verify.sh, si resulta apropiado para el soporte de plataformas seleccionado.

Los agentes, contribuidores y CI deben ejecutar los mismos criterios.

El conjunto debe cubrir:

- Formatting.
- Workspace compilation.
- Clippy estricto.
- Tests.
- Doc tests.
- Rustdoc warnings.
- MSRV.
- Feature configurations soportadas.
- Cargo deny.
- Cargo machete.
- Source quality.
- Dependency boundaries.
- Generated documentation freshness.
- Secret checks.
- Attribution checks.
- Architecture checks.
- Conformance.
- End-to-end.
- Installation smoke test.

Para las configuraciones compatibles, utiliza comandos equivalentes a:

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --workspace --doc --locked
cargo deny check
cargo machete
```

Verifica también la configuración sin default features cuando forme parte del contrato.

Si existen features legítimamente incompatibles entre sí, define una matriz explícita de combinaciones soportadas en lugar de exigir una combinación inválida.

No mantengas dos definiciones distintas de correctness: una local y otra en CI.

Los scripts de enforcement también necesitan fixtures negativas que demuestren que detectan violaciones reales.

## 146. Quality review independiente de CI

CI verde es necesario, pero insuficiente.

Cada PR debe recibir una revisión específica de calidad Rust.

El reviewer debe buscar:

- Strings semánticamente incorrectos.
- IDs sin tipo.
- Duplicación.
- Traits innecesarios.
- Traits demasiado amplios.
- Enums que cierran indebidamente la extensibilidad.
- Código generado excesivo.
- Abstracciones sin consumidores.
- Errores borrados.
- Ownership artificial.
- Clones innecesarias.
- Allocations evitables.
- Locks demasiado amplios.
- APIs públicas innecesarias.
- Validaciones duplicadas.
- JSON utilizado como modelo.
- Leaks de almacenamiento.
- Leaks de transporte.
- Efectos no supervisados.
- Estados inválidos representables.
- Lints silenciados.
- Tests superficiales.
- Documentación falsa o desactualizada.

No delegues esta revisión exclusivamente al agente que escribió el código.

Los hallazgos materiales bloquean el merge.

## 147. Revisión de contratos compartidos antes de implementación

Recupera la disciplina cross-workstream de Norte SDK.

Si un subagente pretende introducir o modificar:

- Un crate.
- Un trait público.
- Un identificador de dominio.
- Una API de almacenamiento.
- Un contrato de ejecución.
- Una frontera de autorización.
- Una layer.
- Un error compartido.
- Un schema.
- Una abstracción de concurrencia.
- Una dependencia transversal.

Debe presentar primero:

- Caminos y símbolos existentes inspeccionados.
- Propietario semántico.
- Consumidores.
- Diferencia real que justifica el cambio.
- Alternativas.
- Contrato propuesto.
- Invariantes.
- Impacto sobre otros workstreams.

El integrador revisa la frontera antes de que varios agentes construyan sobre ella.

No permitas que agentes independientes resuelvan un mismo problema mediante contratos incompatibles.

Los cambios internos dentro de una frontera ya consolidada no requieren burocracia adicional.

## 148. Normativa permanente de AGENTS.md

AGENTS.md de North debe contener las reglas efectivas de ingeniería de este append.

No deben existir solamente dentro de esta conversación.

El documento debe ser lo suficientemente completo para que un futuro agente que no conozca Norte Code comprenda:

- Qué código está prohibido.
- Qué garantías son obligatorias.
- Cómo se diseñan tipos.
- Cómo se diseñan traits.
- Cómo se organiza Rust.
- Cómo se verifica una frontera.
- Qué dependencias se permiten.
- Cómo se prueba.
- Cómo se documenta.
- Cómo se realiza un PR.
- Cuándo se permite merge.
- Cómo se limpia Git.

No convertir AGENTS.md en un duplicado gigantesco de ARCHITECTURE.md.

AGENTS.md contiene reglas de ingeniería y comportamiento.

ARCHITECTURE.md contiene el modelo normativo del sistema.

Los documentos de referencia contienen contratos y detalles que necesitan una fuente única.

Todas las instrucciones entregadas a subagentes deben remitir a estos documentos.

## 149. Auditoría de gaps que aún no hemos identificado

Antes de iniciar la implementación, asigna un frente independiente exclusivamente a detectar carencias de este mandato.

Debe comparar:

- Mandato fundacional.
- Este append.
- AGENTS.md históricos.
- Arquitecturas existentes.
- Tests históricos.
- Source quality gates.
- Dependency gates.
- Bugs relevantes de Norte Code.
- Contratos actuales de Norte SDK.
- Contratos actuales de RAEP.
- Modelo de ICR.

No debe limitarse a resumir documentos.

Debe buscar contradicciones, decisiones incompletas y garantías que se perderían en la nueva arquitectura.

Debe producir una matriz que clasifique cada regla como:

- Adoptada.
- Adaptada.
- Reemplazada.
- No aplicable.
- Pendiente de resolución.

Toda omisión relevante debe justificarse.

No recuperar reglas obsoletas solamente por exhaustividad.

No asumir que una regla escrita fue realmente cumplida por Norte Code.

Distingue la intención normativa de la implementación efectiva.

## 150. Criterio de aceptación definitivo

North no está listo porque tiene menos líneas.

North está listo cuando tiene menos complejidad accidental, mejores contratos, mayor separación semántica y garantías verificables.

No debe contener:

- Identificadores de dominio sin tipo.
- Estados representados mediante strings.
- Metadata arbitraria para semántica conocida.
- Un core condicionado por SQLite.
- Un core condicionado por RAEP.
- Un dispatcher por extensión.
- Un catálogo de proveedores.
- Un agent loop impuesto.
- Plugins funcionales.
- Built-ins de políticas.
- Clientes adicionales.
- Wrappers innecesarios.
- Traits ceremoniales.
- Lifecycle duplicado.
- Abstracciones paralelas.
- Errores borrados.
- Panics evitables.
- Aritmética que corrompa invariantes.
- Dependencias innecesarias.
- Código muerto.
- Tests debilitados.
- Documentación mantenida por duplicación.
- Ramas abandonadas.
- PR gigantescos.
- Excepciones de calidad convertidas en deuda permanente.

No introduzcas una implementación solamente porque alguien podría necesitarla en el futuro.

Construye contratos pequeños, abiertos cuando corresponda, fuertemente tipados y con ownership inequívoco.

Utiliza las dependencias existentes como infraestructura, no como inspiración para reimplementarlas.

Cuando una regla pueda imponerse mediante el compilador, un trait, un tipo, un lint o una comprobación automática, no confíes únicamente en que un agente recuerde respetarla.

La arquitectura debe hacer que escribir código incorrecto resulte difícil.

El proceso de desarrollo debe impedir que una implementación aparentemente funcional pero arquitectónicamente incorrecta llegue a main.

Integra únicamente cambios que satisfagan estas garantías, realiza los merges autorizados y elimina ramas y worktrees innecesarios.

Esta disciplina comienza en el primer commit, no después del primer release.
