# Ledger de aceptación

Cada resultado se vincula a commit exacto, comando reproducible, plataforma, versión/backend, resultado y límites. Ninguna fila verde por diseño, CI pendiente, librería aislada o ausencia de fallo. Estados: definido, revisado, implementado, verificado, bloqueado, no aplicable. En fase 0 W01–W23 quedan definidos exclusivamente; la prueba de dependencias se registra aparte, no cierra resultados de North.

| ID | Gate y test discriminante | Evidencia que lo cerrará |
|---|---|---|
| W01 | Alcance y ownership; workspace e interfaces sin productos históricos, cliente alternativo o plugins. | Inventario y revisión de APIs/executables; fixture no se instala. |
| W02 | Investigación, comparaciones y decisiones antes de código; trazabilidad con fechas y fuentes. | Revisión independiente por SHA del contrato y todos los §§; pendientes con razón y mapa de etapa. |
| W03 | Vocabulario, scopes e IDs explícitos; dos recursos con igual sufijo pero diferente ámbito no comparten estado. | Rustdoc, negativo de tipos y scoped storage. |
| W04 | IDs, estados, errores y límites validados; fallos no se aplanan ni se reportan como terminal correcto. | Compile-fail de IDs cruzados, constructores invalidados, reuso de admisión; suites de aritmética y errores. |
| W05 | Runtime embebible, grafo, único owner, sin dependencias prohibidas. | cargo metadata --locked, features/targets y standalone; mutaciones de fixture por alias, source, build/dev/target y duplicados. |
| W06 | Norte SDK registral, configuración explícita, binding, streaming/límites, errores/parcial, continuity. | Exacto lock; binario con proveedor determinista y ruta live sólo cuando autorizada; truncado y evento tras Finish; binding alterno no lee continuity. |
| W07 | ICR real: un binding/validación cambia por facts verificables; offline explícito; provenance y estados de conocimiento. | Resolver real a revisión fija, pruebas Known/Unknown/Disputed/Ambiguous y fecha/condición. Host deniega aún con soporte. Grafo final sin Git Norte. |
| W08 | RAEP como única frontera, no parser/retry/cliente propio. | Official peer, carriers sólo si se anuncian; autenticación, error de incompatibilidad y vínculo principal+scope+sesión probado, no igualdad de ID crudo. |
| W09 | Conformidad storage con memory fixture y durable por mismo trait; CAS, atomicidad, idempotencia, aislamiento y bounded reconciliation. | Dos backends, test determinista de un ganador, intento rechazado conserva estado, reopened exacto, fallo en cada frontera de escritura. |
| W10 | Authority/fencing: grants revocables, leasing e interacción protegida, semántica de admisión. | Carreras con takeover mismo owner, detach, expiry, epoch, pérdida de fence, duplicado; resp sin evidencia rechazada; accepted-before no se convierte en duplicate. |
| W11 | Lifecycle, cancelación, supervisión, shutdown; efecto externo incierto no se reintenta. | Carreras cancel/terminal, shutdown/admission, fallo durable antes y después de intención/resultado; no actividad post-shutdown sin clasificación. |
| W12 | Inputs/outputs heterogéneos, tercera operación sin editar core/CLI, capabilities autorizadas, operaciones y vistas sin motor paralelo. | Fixtures estáticas tipadas y descubrimiento/invocación pública; lectura revocada, escritura limitada e interacción correlacionada, schema del tipo efectivo. |
| W13 | Recovery canon, replay, fresh client, gap honesto, ningún resubmit. | Procesos separados y estado CLI independiente; abrupt restart en múltiples ventanas; ACK ≤6 si se reciben 8 posiciones y sólo se aplican 6; prueba del caso retenido y del gap; test extiende el freeze, no recicla mismo cursor. |
| W14 | Observabilidad y accounting bounded sin PII ni acumulación de snapshots. | Fixture de usage final/parcial, ausencia ≠ cero, identidad por attempt, secretos no aparecen en logs/Debug. |
| W15 | Daemon/CLI efectivos, administración local segura tras reinicio, servicio no equivale a HTTP 200 o PID. | Binarios reales, profile vacío, readiness autenticada, servicio equivocado/remote/PID reciclado rechazados, stdout/exit efectivos. |
| W16 | Integración completa: build/streaming/ICR/operaciones/seguridad/recovery/shutdown/instalación. | Matriz completa e inspección independiente por SHA; runner dinámico no sustituye el composition root. |
| W17 | Performance reproducible: auth/admisión/store/proyección/delivery separados de latencia del proveedor. | Cold/warm, p50/p95/p99, rate/bytes/memoria/activas bajo saturación; fixture, plataforma y límites registrados. Sin microbenchmark presentado como mejora end-to-end. |
| W18 | Docs públicas y ejemplos verificables, configuración/schemas/help derivados. | Rustdoc con ejemplos ejecutados, generación limpia, links, normativa vs implementación. |
| W19 | Git/identidad/merge; mensajes completos y configuración humana sin manipular. | Validar author/committer, staged message y todos los commits; revisión y CI de SHA exactos, merge y post-CI, eliminación segura sólo dentro de North. |
| W20 | Punto único de verificación/CI, cargo lints, versiones/lock/licencias/source/distribución. | fmt/clippy/test/docs/no-default/MSRV/deny/machete, instalación limpia y checks de grafo; CI por SHA y fixtures negativos. |
| W21 | Generic-first sin JSON dinámico propio, sin roundtrip para tipos conocidos. | Positivo: consumer sin Serde y tercera operación sin cambiar core/CLI. Compile-fail: IDs/input de tipo incompatible; lints fallan con macros, aliases o inferencia de JSON. Errores en ejecución: DTO inválido o payload fuera de límites antes de efectos. Rustdoc y revisión de listas exactas de adapter. |
| W22 | Asincronía, ownership y límites efectivos. | Tests de bytes/item/traversal/tiempo/concurrencia/backpressure y ámbito independiente; task join y deadline monotónico. |
| W23 | Rust/source quality; sin silenciamiento, abandono, API más amplia para tests, ni archivos fuera de control. | lints heredados; pruebas negativas de checker para omitir herencia/renombrar/exención vencida; pedantic, auditoría y métricas revisadas. |

## Evidencia del primer corte, no aceptación final

La revisión para fase 1 tiene un alcance deliberadamente menor que el candidato.
Identidad exacta y CI constan en el PR que integra este corte.

| Gates parciales | Escenario observado | Reproducción |
|---|---|---|
| W04, W05, W20 | Rust 1.89.0 y estable en Linux; límites de dependencias sobre metadata resuelta, un Norte en crates.io, Rustdoc y Clippy estricto. | `sh scripts/verify.sh` en un checkout limpio. |
| W06, W07, W08, W15 | Procesos reales: en modo explícito y modo ICR conocido, un prompt cruza RAEP WS y el SDK, emite UTF-8 antes del terminal, y no se vuelve a enviar. Bearer inválido y binding ICR diferente se rechazan. | `python3 tests/first_inference.py` y `python3 tests/first_inference.py --icr`; proveedor SSE local determinista, no live. |
| W09, W11, W14 | Mismo contrato ejercitado con fixture y SQLite, CAS, fallo antes del efecto, recibo bajo saturación, huérfano sin espera infinita, observaciones acotadas, ciclos de inicio y cierre y usage tardío/parcial. | `cargo test --workspace --locked`. Store reabre filas reales, no acredita que el journal de RAEP sobreviva al proceso. |
| W13 parcial | Cliente oficial recibe 8, confirma 6 y envía ACK 6; el hueco deja explícita la pérdida y la reconexión solicita 6 sin resubmit. | `cargo test --locked -p north-cli --test ack_boundary`; carrier tipado de prueba, no bootstrap tras reinicio. |

## Segundo test discriminante de W13

El proceso productor y un observador nuevo, sin cursor previo, aplican los
mismos siete eventos durante una ventana retenida. Tras ACK del observador,
otro proceso recibe una discontinuidad correlacionada y ningún dato.
Credencial inválida no accede al replay. El proveedor local sólo recibe la
solicitud original. Reproducir con
`python3 tests/first_inference.py --status-peer --recovery-peer` después del
build en Linux; comandos, alcance y límites en
[Decisión 0003](decision-0003-live-retention.md). No cierra W13.

## Descubrimiento desde la CLI (W12 parcial)

`python3 tests/discovery_foreground.py` ejercita ambos binarios en Linux.
La credencial inválida se rechaza sin stdout; la credencial de diagnóstico
ve el agente público sin contratos de operación; el propietario recibe el
descriptor autorizado de estado v1, de lectura y limitado a ejecuciones.
No se abre una conexión con el proveedor ni se crea una sesión. La CLI
sólo imprime un documento acotado a partir de los tipos RAEP oficiales;
el campo negociado es la intersección de la oferta de esa conexión.
No prueba invocación genérica, revocación viva ni interacciones protegidas.

## Lectura retenida desde la CLI (W13 parcial)

`python3 tests/first_inference.py --status-peer --recovery-peer` comprueba
que dos invocaciones independientes de `north observe` leen el mismo
prefijo visible desde el origen, sin tomar el control ni reclamar eventos.
El fixture rechaza credenciales inválidas, una sesión inexistente y el
origen después de que otro cliente autoriza su reclamación. No hay nuevos
POST al proveedor por observar. El resultado es una proyección de texto
y estados, no todos los eventos ni recuperación entre arranques.

## Reinicio del host y exclusión modelada (W13 parcial)

En Linux, dos salidas de proceso omiten el cierre ordenado. El supervisor
real reabre SQLite: un trabajo admitido sin Start queda Cancelled; los
que ya hicieron Start, cancelaban o enviaron un fragmento de texto quedan
Indeterminate. Se conservan recibos, IDs, texto UTF-8 y observaciones
canónicas. Sólo el trabajo nuevo origina una solicitud SSE local y
ninguno de los reintentos abre otra conexión al proveedor. Reproducir con
`cargo test --locked -p north-daemon --bin northd process_lease_and_crash_recovery`.

`cargo test --locked -p north-daemon --test recovery_bridge` prueba en SQLite
desechable exclusión atómica entre sellado y admisión, avance de fence,
rechazo de tickets de otro propietario, ámbito o sesión incluso con
identidades colisionantes, y rollback del marcador si falla la escritura
del recibo. Son transacciones del **fixture**, no un journal RAEP ni una
migración de producción. Véase el [diseño propuesto](decision-0006-durable-recovery-draft.md).
La prueba del supervisor usa claves de dominio, no un cliente RAEP que
recupere después del reinicio; esa parte de W13 sigue abierta.

## Conformidad y reinicio RAEP aislados (W13 parcial)

`cargo test --locked -p north-daemon --bin northd store::journal_fixture::port`
ejecuta la suite de almacenamiento del RAEP fijado y la prueba en dos
procesos. Una ejecución terminada con el host y el SDK reales deja siete
eventos y su checkpoint antes de salir sin cierre ordenado. El proceso
nuevo, que recibe sólo el ID de sesión, rechaza primero el lease ajeno vivo.
Tras avanzar el reloj de prueba hasta su vencimiento exacto, conserva el
stream e iguala los siete envelopes tipados con un token mayor; el
anterior se rechaza. No se llama al puerto de ejecución en el segundo
proceso y el proveedor SSE local recibe una sola solicitud total.

Se prueba el dispatcher RAEP, no el carrier WebSocket ni la CLI tras ese
reinicio. Son dos bases desechables y sólo el caso de ejecución terminada.
No acreditan admisión atómica entre journal y host ni recuperación durante
inferencia. La composición de producción no anuncia DurableRecovery.

## Caída entre reserva y admisión (W13 parcial)

En Linux, `cargo test --locked -p north-daemon --bin northd pre_admit::`
ejecuta dos procesos contra el formato desechable NRBF/1. El primer
proceso sale con el Submit reservado por RAEP y con su marca durable,
pero antes de llamar al host y sin fila de ejecución. Después del
vencimiento controlado del lease, un observador nuevo provoca la
reconciliación por el dispatcher oficial: el host prueba que ese Submit
no se inició y lo rechaza. Reenviar su clave no crea trabajo; una
invocación distinta con idéntico mensaje termina con una única llamada al
proveedor SSE de prueba y la única fila de ejecución. El oráculo del
proceso padre no observa ninguna solicitud antes de la invocación nueva.

Esta prueba usa una conexión SQLite compartida entre el journal y el
host privado de prueba. No verifica un reinicio durante inferencia,
reconexión WebSocket tras la caída, cierre durable, reloj real, migración
ni activación de DurableRecovery en producción.

## Caída con inferencia en curso (W13 parcial)

`cargo test --locked -p north-daemon --bin northd in_flight::` usa el
mismo formato de prueba y dos procesos Linux. El proveedor SSE de prueba
entrega sólo `café ` y deja el socket abierto. El primer proceso confirma
que la aceptación, el prefijo de cuatro eventos y su cursor ya están
guardados, y sale sin cierre ordenado. Un observador nuevo recupera
exactamente los cuatro eventos y recibe el cierre del mensaje y un
resultado indeterminado, con la misma ejecución y sin duplicar el texto.
La reapertura no vuelve a llamar al puerto Submit, la misma solicitud
conserva su ID de ejecución y el proveedor recibe una sola solicitud.

La recuperación del corte anterior, entre el commit del host y
`Accepted` de RAEP, tiene una prueba transaccional aparte. No es otro
reinicio de proceso. Ninguno verifica la reconexión por el transporte
real ni habilita la recuperación en producción.

## Comprobación local de W15

En Linux, la CLI real comprueba el arranque esperado por RAEP con una
credencial sólo de descubrimiento. Distingue un arranque distinto, un
localizador inactivo y un listener que no contesta; no repite la inferencia
al reiniciar. Reproducir con `python3 tests/local_service.py` después del
build. Véanse alcance y límites en la
[Decisión 0004](decision-0004-local-service.md). No acredita distribución
ni sustitución del localizador durante un descubrimiento exitoso.

## Verificación de instalación y medición (parciales)

- W20: instalación temporal de ambos binarios desde un árbol Git, con
  build Linux de prueba y dependencias bloqueadas en caché. Ejercitados
  selección explícita/ICR y estado local. No prueba una caché vacía,
  distribución ni licencias para publicar.
- W17: 100/100 muestras calientes para cada espera simulada de 0 y 50 ms
  (5 muestras frías y 5 de calentamiento adicionales por serie). Esto
  verifica el procedimiento en Debug, no fija un criterio de rendimiento
  Release ni estima los costes del proveedor.

- W17: caso concurrente con dos solicitudes retenidas y una tercera
  rechazada sin enviar al proveedor ni crear una ejecución. Ambas
  originales terminan y una solicitud nueva entra con el mismo daemon.
  El rechazo aún es `BackendFailure`; no verifica fairness, throughput
  concurrente ni un contrato de error específico de capacidad.

Comandos, condiciones y límites en [Verificación](verification.md).

No acreditado: I/O de proveedor live, distribución para otras plataformas, operaciones heterogéneas públicas completas, revocación en vivo, fencing de interacciones protegidas, recovery RAEP durable, bootstrap después de retención y administración del ciclo de servicio más allá de la CLI foreground en Linux. W10, W12, W13, W16 y los gates de candidato correspondientes siguen abiertos.
