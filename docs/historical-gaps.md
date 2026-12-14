# Matriz de riesgos históricos

| ID | Evidencia y situación anterior | Regla para North | Clasificación | Test / dueño |
|---|---|---|---|---|
| H01 | NC store/commit, store_conformance: CAS y rechazo sin alterar estado; store y query proyectaban Value, wire y consultas dependientes del backend. | Contrato transaccional por invariante, proyección en adapter; CAS y dueños acotados, nunca backend en core. | Adaptada | W09, runtime/store |
| H02 | NC effects.rs limitaba journal a cuatro nombres, ignoraba fallo de settle. | Intent/receipt genéricos y fallo explícito; no repetir efecto potencial. | Reemplazada | W09/W11, runtime |
| H03 | NC restart.rs sólo terminal sin ACK; replay_state cursor confirmado no reconstruye marco. | Pruebas distintas para confirmación crash-safe, reinicio de terminal y en vuelo. | Adaptada | W13, daemon y CLI |
| H04 | NC managed/expired: fresh client tras gap no recupera; RAEP dispatch exige attachment válido. | Autorizar otro attachment o fail closed; nunca fabricar posición o re-submit. | Pendiente de prueba | W13, RAEP/CLI |
| H05 | NC managed/workspace_scope y quarantine: validar ownership antes de reparar o recuperar. | Cuarentena limitada y scoped antes de acceso; demás scopes progresan. | Adoptada | W09/W13, runtime/store |
| H06 | RAEP #3/NC host: is_current, fallback y native TypeId no prueban admisión vigente. | Host y upstream deben ordenar y firmar alcance de controller; rechazo sin prueba. | Pendiente de upstream/host | W10, runtime/RAEP |
| H07 | SDK usage snapshot y Finish no anclan finalización. | Último snapshot por intento, cache dentro de input, límites y continuidad opaca. | Adaptada | W06/W14, SDK adapter |
| H08 | NC service/process: HTTP 200 ajeno, PID reciclado, fallback CWD, log leído entero. | Instancia franqueada por credencial, no barrido de procesos ni CWD, logs bounded y propiedad del supervisor. | Reemplazada | W15, daemon/CLI |
| H09 | NC shutdown timeout tardío y pressure observer lentos. | Deadline total, fanout/acumulación acotados, scopes independientes. | Adaptada | W11/W17/W22, runtime |
| H10 | NC CI legacy y check_graph --no-deps no cubrían aliases/targets o gate de atribución; SDK/ICR/RAEP sí tienen piezas. | Full IDs/kinds/features/source/targets y cuerpo entero en rango, checkers con fixtures negativos. | Reemplazada | W05/W19/W20, CI |
| H11 | NC runtime acceptance y extensión con perfiles/ABI/renderer. | Binarios reales y hashes/instalación nueva; no TUI/ABI/product plugins ni dev permanente. | Adaptada; UI/ABI no aplica | W01/W16, release |
| H12 | NC Summary/Raep1 y tres rutas RAEP fijas congeladas. | Declaración de operación tipada produce schemas/registro RAEP; tercera operación no cambia CLI/daemon/core. | Reemplazada | W12/W21, extensión |
| H13 | ICR hard-pin Norte git; docs vs capacidades evaluadas; permissive Value upstream. | Prueba registral única, estado de Knowledge y procedencia, exact binding, tipado adapter. | Adaptada | W05/W07, ICR |
| H14 | RAEP/NorteCode separan replay journal vs state, aber cross-journal crash no es atomicidad por magia. | Fuente durable distinta, reserva idempotente, recuperación segura si un lado avanzó. | Adoptada | W09/W13, store/RAEP |
