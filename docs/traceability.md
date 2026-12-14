# Trazabilidad del mandato

Esta matriz enlaza la fuente normativa íntegra por documento y sección; las obligaciones internas de una sección son acumulativas, no se reducen al título o a una sola prueba. Toda fila apunta a una sección A de [arquitectura](../ARCHITECTURE.md) o a [AGENTS.md](../AGENTS.md), y a un gate W de [aceptación](acceptance.md). Una clasificación de diseño **no** significa que exista código o que la prueba haya pasado. Una excepción se resuelve con la regla posterior, no borrando el texto original. Si dos reglas implican mecanismos distintos de enforcement, el revisor debe comprobar ambas en la fuente y registrar evidencia adicional en el gate.

## Precedencia

1. [Mandato fundacional](mandate/00-fundacion.md), secciones 0–100.
2. [Disciplina Rust y almacenamiento](mandate/01-rust-y-storage.md), secciones 101–150.
3. [Generic-first y cero JSON dinámico](mandate/02-generics.md), secciones 151–166.

## Índice exhaustivo

| Fuente § | Requisito original | Tratamiento de diseño | Dueño / gate | Nota cuando cambia |
|---|---|---|---|---|
| [§0](mandate/00-fundacion.md) | Naturaleza de este mandato | Adoptado | A1 / W01 |  |
| [§1](mandate/00-fundacion.md) | Qué es North | Adoptado | A1 / W01 |  |
| [§2](mandate/00-fundacion.md) | Ecosistema y fronteras | Adoptado | A1 / W01 |  |
| [§3](mandate/00-fundacion.md) | No comenzar implementando | Adoptado | A7 / W02 |  |
| [§4](mandate/00-fundacion.md) | Reference-driven development | Adoptado | A7 / W02 |  |
| [§5](mandate/00-fundacion.md) | Auditoría histórica de Norte Code | Adoptado | A7 / W02 |  |
| [§6](mandate/00-fundacion.md) | Subagentes Astra obligatorios | Adoptado | A7 / W02 |  |
| [§7](mandate/00-fundacion.md) | Ninguna decisión arquitectónica silenciosa | Adoptado | A7 / W02 |  |
| [§8](mandate/00-fundacion.md) | Clasificación de responsabilidades | Adoptado | A1 / W03 |  |
| [§9](mandate/00-fundacion.md) | Criterios de admisión al core | Adoptado | A1 / W03 |  |
| [§10](mandate/00-fundacion.md) | Vectores que deben cuestionarse | Adoptado | A1 / W03 |  |
| [§11](mandate/00-fundacion.md) | Hipótesis de core | Adoptado | A1 / W03 |  |
| [§12](mandate/00-fundacion.md) | El vocabulario es una decisión arquitectónica | Adoptado | A1 / W03 |  |
| [§13](mandate/00-fundacion.md) | Identidad y relaciones | Adoptado | A1 / W03 |  |
| [§14](mandate/00-fundacion.md) | Traits como fundamento de extensibilidad | Adoptado | A5 / W04 |  |
| [§15](mandate/00-fundacion.md) | Diseño de traits | Adoptado | A5 / W04 |  |
| [§16](mandate/00-fundacion.md) | Layers y composición | Adoptado | A5 / W04 |  |
| [§17](mandate/00-fundacion.md) | Código fuertemente tipado | Adoptado | A5 / W04 |  |
| [§18](mandate/00-fundacion.md) | Filosofía de implementación | Adoptado | A5 / W04 |  |
| [§19](mandate/00-fundacion.md) | Estructura de crates | Adoptado | A2 / W05 |  |
| [§20](mandate/00-fundacion.md) | Norte SDK: crates.io obligatorio | Adoptado | A6 / W06 |  |
| [§21](mandate/00-fundacion.md) | Semántica de inferencia | Adoptado | A6 / W06 |  |
| [§22](mandate/00-fundacion.md) | Continuity y respuestas opacas | Adoptado | A6 / W06 |  |
| [§23](mandate/00-fundacion.md) | ICR: integración real y tipada | Adaptado | A6 / W07 | Prueba ICR con sustitución explícita al registro, sin duplicación de tipos. |
| [§24](mandate/00-fundacion.md) | RAEP: reference-driven, no reimplementación | Adoptado | A2,A6 / W08 |  |
| [§25](mandate/00-fundacion.md) | Independencia del runtime respecto a RAEP | Adoptado | A2,A6 / W08 |  |
| [§26](mandate/00-fundacion.md) | Journal protocolario frente a persistencia de dominio | Adoptado | A3 / W09 |  |
| [§27](mandate/00-fundacion.md) | Fencing de RAEP | Pendiente | A4 / W10 | Revisión aceptada y RAEP+host ordenados atómicamente; mientras tanto fail closed. |
| [§28](mandate/00-fundacion.md) | Modelo de ejecución | Adoptado | A3 / W11 |  |
| [§29](mandate/00-fundacion.md) | Un solo lifecycle autoritativo | Adoptado | A3 / W11 |  |
| [§30](mandate/00-fundacion.md) | Lifecycle terminal | Adoptado | A3 / W11 |  |
| [§31](mandate/00-fundacion.md) | Cancelación y supervisión | Adoptado | A3 / W11 |  |
| [§32](mandate/00-fundacion.md) | Concurrencia y scheduling | Adoptado | A3 / W11 |  |
| [§33](mandate/00-fundacion.md) | Efectos externos e incertidumbre | Adoptado | A3 / W11 |  |
| [§34](mandate/00-fundacion.md) | Estado autoritativo | Adaptado | A3 / W09 |  |
| [§35](mandate/00-fundacion.md) | Persistencia | Reemplazado | A3 / W09 | §§102–106 sustituyen toda lectura que ate el dominio a DB. |
| [§36](mandate/00-fundacion.md) | Lecciones concretas de persistencia histórica | Adaptado | A3 / W09 |  |
| [§37](mandate/00-fundacion.md) | Fork y rewind quedan fuera | No aplica: excluido | A1 / W01 | No crear entidades ni APIs para fork/rewind. |
| [§38](mandate/00-fundacion.md) | Estado e inferencia | Adaptado | A3,A6 / W06 |  |
| [§39](mandate/00-fundacion.md) | Definición de extensión | Adoptado | A5 / W12 |  |
| [§40](mandate/00-fundacion.md) | Prohibición de plugins en esta etapa | Adoptado como prohibición | A5 / W12 |  |
| [§41](mandate/00-fundacion.md) | Operaciones y capacidades | Adoptado | A5 / W12 |  |
| [§42](mandate/00-fundacion.md) | Eliminar la desconexión histórica de Norte Code | Adoptado | A5 / W12 |  |
| [§43](mandate/00-fundacion.md) | Registro y composición | Adoptado | A5 / W12 |  |
| [§44](mandate/00-fundacion.md) | Interacciones genéricas | Adoptado | A5 / W12 |  |
| [§45](mandate/00-fundacion.md) | Representaciones sin interfaz | Adoptado | A5 / W12 |  |
| [§46](mandate/00-fundacion.md) | Modelo de confianza | Adoptado | A4 / W10 |  |
| [§47](mandate/00-fundacion.md) | Autoridad fundamental | Adoptado | A4 / W10 |  |
| [§48](mandate/00-fundacion.md) | Revocación y operaciones activas | Adoptado | A4 / W10 |  |
| [§49](mandate/00-fundacion.md) | Fencing y TOCTOU | Pendiente | A4 / W10 | Exige aceptación independiente de carrera; is_current no vale. |
| [§50](mandate/00-fundacion.md) | Recursos, credenciales y límites | Adoptado | A4 / W10 |  |
| [§51](mandate/00-fundacion.md) | Modelo de errores | Adoptado | A5 / W04 |  |
| [§52](mandate/00-fundacion.md) | Recovery | Adaptado | A3,A6 / W13 | Pruebas distintas de reinicio, reconexión y cliente sin checkpoint. |
| [§53](mandate/00-fundacion.md) | Observabilidad | Adoptado | A3,A4,A6 / W14 |  |
| [§54](mandate/00-fundacion.md) | Usage y contabilidad | Adoptado | A3,A4,A6 / W14 |  |
| [§55](mandate/00-fundacion.md) | Daemon | Adoptado | A2,A6 / W15 |  |
| [§56](mandate/00-fundacion.md) | Únicamente CLI | Adoptado | A2,A6 / W15 |  |
| [§57](mandate/00-fundacion.md) | Aislamiento estricto del mecanismo comunicativo de CLI | Adoptado | A2,A6 / W05,W08,W15 |  |
| [§58](mandate/00-fundacion.md) | Experiencia mínima de CLI | Adoptado | A2,A6 / W15 |  |
| [§59](mandate/00-fundacion.md) | Configuración y deployment | Adoptado | A2,A6 / W15 |  |
| [§60](mandate/00-fundacion.md) | Desarrollo vertical | Adoptado | A7 / W02 |  |
| [§61](mandate/00-fundacion.md) | Control de complejidad | Adoptado | A7 / W02 |  |
| [§62](mandate/00-fundacion.md) | Prohibición de estados intermedios permanentes | Adoptado | A7 / W02 |  |
| [§63](mandate/00-fundacion.md) | Responsabilidad del orquestador | Adoptado | A7 / W02 |  |
| [§64](mandate/00-fundacion.md) | Trabajo de subagentes | Adoptado | A7 / W02 |  |
| [§65](mandate/00-fundacion.md) | Paralelismo | Adoptado | A7 / W02 |  |
| [§66](mandate/00-fundacion.md) | Consolidación | Adoptado | A7 / W02 |  |
| [§67](mandate/00-fundacion.md) | Informes | Adoptado | A7 / W02 |  |
| [§68](mandate/00-fundacion.md) | Filosofía de pruebas | Adoptado | A7 / W16 |  |
| [§69](mandate/00-fundacion.md) | Fixtures permitidas | Adoptado | A7 / W16 |  |
| [§70](mandate/00-fundacion.md) | Matriz de aceptación fundamental | Adoptado | A7 / W16 |  |
| [§71](mandate/00-fundacion.md) | Pruebas de carrera | Adoptado | A7 / W16 |  |
| [§72](mandate/00-fundacion.md) | End-to-end | Adoptado | A7 / W16 |  |
| [§73](mandate/00-fundacion.md) | Performance como propiedad arquitectónica | Adoptado | A2 / W17 |  |
| [§74](mandate/00-fundacion.md) | Benchmarks reproducibles | Adoptado | A2 / W17 |  |
| [§75](mandate/00-fundacion.md) | Medición de complejidad | Adoptado | A2 / W17 |  |
| [§76](mandate/00-fundacion.md) | Documentación desde el inicio | Adoptado | AGENTS,A7 / W18 |  |
| [§77](mandate/00-fundacion.md) | README | Adoptado | AGENTS,A7 / W18 |  |
| [§78](mandate/00-fundacion.md) | ARCHITECTURE | Adoptado | AGENTS,A7 / W18 |  |
| [§79](mandate/00-fundacion.md) | AGENTS.md | Adoptado | AGENTS,A7 / W18 |  |
| [§80](mandate/00-fundacion.md) | Documentación Rust | Adoptado | AGENTS,A7 / W18 |  |
| [§81](mandate/00-fundacion.md) | Decisiones arquitectónicas | Adoptado | AGENTS,A7 / W18 |  |
| [§82](mandate/00-fundacion.md) | Repositorio nuevo | Adoptado | AGENTS,A7 / W19 |  |
| [§83](mandate/00-fundacion.md) | Estrategia de ramas | Adaptado | AGENTS,A7 / W19 |  |
| [§84](mandate/00-fundacion.md) | Higiene Git obligatoria | Adoptado | AGENTS,A7 / W19 |  |
| [§85](mandate/00-fundacion.md) | Commits | Adoptado | AGENTS,A7 / W19 |  |
| [§86](mandate/00-fundacion.md) | Autoría y atribución | Adoptado | AGENTS,A7 / W19 |  |
| [§87](mandate/00-fundacion.md) | Pull requests | Adoptado | AGENTS,A7 / W19 |  |
| [§88](mandate/00-fundacion.md) | Revisión de PR | Adoptado | AGENTS,A7 / W19 |  |
| [§89](mandate/00-fundacion.md) | Autorización de merge | Adoptado | AGENTS,A7 / W19 | Sólo North, CI exacto y las protecciones de GitHub intactas. |
| [§90](mandate/00-fundacion.md) | Respuesta y estado de PR | Adoptado | AGENTS,A7 / W19 |  |
| [§91](mandate/00-fundacion.md) | Estado final de Git | Adoptado | AGENTS,A7 / W19 |  |
| [§92](mandate/00-fundacion.md) | CI desde el principio | Adoptado | AGENTS / W20 |  |
| [§93](mandate/00-fundacion.md) | Enforcement arquitectónico | Adoptado | AGENTS / W20 |  |
| [§94](mandate/00-fundacion.md) | Dependencias | Adoptado | AGENTS / W20 |  |
| [§95](mandate/00-fundacion.md) | Distribución | Adoptado | AGENTS / W20 |  |
| [§96](mandate/00-fundacion.md) | Qué significa que North esté funcional | Adoptado | A7 / W16 |  |
| [§97](mandate/00-fundacion.md) | Qué significa que North esté arquitectónicamente listo | Adoptado | A7 / W16 |  |
| [§98](mandate/00-fundacion.md) | No-goals | No aplica: excluido | A1 / W01 | Los no-goals son regresiones de alcance, no trabajo pendiente. |
| [§99](mandate/00-fundacion.md) | Informe final de campaña | Adoptado | A7 / W02 |  |
| [§100](mandate/00-fundacion.md) | Instrucción operativa final | Adoptado | A7 / W02 |  |
| [§101](mandate/01-rust-y-storage.md) | Recuperar la disciplina de ingeniería existente | Adaptado | AGENTS / W02 | Política local más estricta; no importar excepciones ni permiso de merge de repos ajenos. |
| [§102](mandate/01-rust-y-storage.md) | Corrección fundamental: storage agnostic | Adoptado | A3 / W09 |  |
| [§103](mandate/01-rust-y-storage.md) | El dominio no contiene semántica de almacenamiento concreto | Adoptado | A3 / W09 |  |
| [§104](mandate/01-rust-y-storage.md) | Contratos de almacenamiento orientados a invariantes | Adoptado | A3 / W09 |  |
| [§105](mandate/01-rust-y-storage.md) | Composición de backends | Adoptado | A3 / W09 |  |
| [§106](mandate/01-rust-y-storage.md) | Conformidad de almacenamiento | Adaptado | A3 / W09 | Mismo contrato con memoria fixture y durable, no simulación de reopen con memoria. |
| [§107](mandate/01-rust-y-storage.md) | Type safety absoluta para valores de dominio | Adoptado | A5 / W04 |  |
| [§108](mandate/01-rust-y-storage.md) | Identificadores abiertos no significa strings | Adoptado | A5 / W04 |  |
| [§109](mandate/01-rust-y-storage.md) | No usar String como alternativa a diseñar el dominio | Adoptado | A5 / W04 |  |
| [§110](mandate/01-rust-y-storage.md) | Newtypes y validación | Adoptado | A5 / W04 |  |
| [§111](mandate/01-rust-y-storage.md) | Parse, don't validate | Adoptado | A5 / W04 |  |
| [§112](mandate/01-rust-y-storage.md) | Eliminar boolean blindness | Adoptado | A5 / W04 |  |
| [§113](mandate/01-rust-y-storage.md) | Estados inválidos deben ser irrepresentables | Adoptado | A5 / W04 |  |
| [§114](mandate/01-rust-y-storage.md) | Enums cerrados frente a interfaces abiertas | Adoptado | A5 / W04 |  |
| [§115](mandate/01-rust-y-storage.md) | Exhaustividad | Adoptado | A5 / W04 |  |
| [§116](mandate/01-rust-y-storage.md) | JSON no es un modelo de dominio | Reemplazado | A5 / W21 | §§151–166 eliminan excepciones Dynamic JSON propias. |
| [§117](mandate/01-rust-y-storage.md) | Serde y esquemas | Adaptado | A5 / W21 |  |
| [§118](mandate/01-rust-y-storage.md) | Traits: contratos abiertos, no interfaces ceremoniales | Adoptado | A5 / W12 |  |
| [§119](mandate/01-rust-y-storage.md) | Generics, associated types y dynamic dispatch | Adoptado | A5 / W12 |  |
| [§120](mandate/01-rust-y-storage.md) | Macros | Adoptado | A5 / W12 |  |
| [§121](mandate/01-rust-y-storage.md) | Single source of truth | Adoptado | A1,A5 / W05 |  |
| [§122](mandate/01-rust-y-storage.md) | No duplicación por conveniencia de dependencias | Adaptado | A1,A5 / W05 | No copiar tipos Norte/RAEP que ya tienen dueño. |
| [§123](mandate/01-rust-y-storage.md) | Errores tipados y preservación de causas | Adoptado | AGENTS,A5 / W04 |  |
| [§124](mandate/01-rust-y-storage.md) | Panic-free Rust | Adoptado | AGENTS,A5 / W04 |  |
| [§125](mandate/01-rust-y-storage.md) | Aritmética y monotonía | Adoptado | AGENTS,A5 / W04 |  |
| [§126](mandate/01-rust-y-storage.md) | Unidades y tiempo | Adoptado | AGENTS,A5 / W04 |  |
| [§127](mandate/01-rust-y-storage.md) | Ownership y borrowing | Adoptado | AGENTS,A5 / W04 |  |
| [§128](mandate/01-rust-y-storage.md) | Async y concurrencia | Adoptado | A2,A4 / W22 |  |
| [§129](mandate/01-rust-y-storage.md) | Unsafe | Adaptado | A2,A4 / W22 | Baseline forbid; excepción futura exige una decisión separada. |
| [§130](mandate/01-rust-y-storage.md) | Resource bounds completos | Adoptado | A2,A4 / W22 |  |
| [§131](mandate/01-rust-y-storage.md) | Organización del código | Adoptado | AGENTS / W23 |  |
| [§132](mandate/01-rust-y-storage.md) | Tamaño y complejidad | Adaptado | AGENTS / W23 | Guardrail, no fragmentar por LOC ni elevar el umbral sin revisión. |
| [§133](mandate/01-rust-y-storage.md) | Duplicación y abstracción | Adoptado | AGENTS / W23 |  |
| [§134](mandate/01-rust-y-storage.md) | API Rust disciplinada | Adoptado | AGENTS / W23 |  |
| [§135](mandate/01-rust-y-storage.md) | Configuración | Adoptado | A2,AGENTS / W15 |  |
| [§136](mandate/01-rust-y-storage.md) | Documentación generada desde el código | Adoptado | AGENTS / W18 |  |
| [§137](mandate/01-rust-y-storage.md) | Rustdoc y comentarios | Adoptado | AGENTS / W18 |  |
| [§138](mandate/01-rust-y-storage.md) | Tests pequeños y discriminantes | Adoptado | AGENTS / W23 |  |
| [§139](mandate/01-rust-y-storage.md) | Compile-time architectural verification | Adoptado | AGENTS / W23 |  |
| [§140](mandate/01-rust-y-storage.md) | Enforcement Rust obligatorio | Adoptado | AGENTS / W23 |  |
| [§141](mandate/01-rust-y-storage.md) | Excepciones de lint | Adoptado | AGENTS / W23 |  |
| [§142](mandate/01-rust-y-storage.md) | Architectural enforcement mediante Cargo metadata | Adoptado | A2,A6 / W05 |  |
| [§143](mandate/01-rust-y-storage.md) | Verificación de Norte SDK e ICR en el grafo efectivo | Adaptado | A6 / W07 | Comprobar grafo final, no sólo el probe. |
| [§144](mandate/01-rust-y-storage.md) | Enforcement de independencia semántica | Adaptado | A2,A6 / W05 | Grafo y pruebas negativas más revisión semántica; lint no basta. |
| [§145](mandate/01-rust-y-storage.md) | Un único sistema de verificación | Adoptado | AGENTS / W20 |  |
| [§146](mandate/01-rust-y-storage.md) | Quality review independiente de CI | Adoptado | AGENTS / W20 |  |
| [§147](mandate/01-rust-y-storage.md) | Revisión de contratos compartidos antes de implementación | Adoptado | AGENTS / W20 |  |
| [§148](mandate/01-rust-y-storage.md) | Normativa permanente de AGENTS.md | Adoptado | AGENTS / W20 |  |
| [§149](mandate/01-rust-y-storage.md) | Auditoría de gaps que aún no hemos identificado | Adaptado | A7 / W02 | Auditoría de gaps exclusiva y clasificación completa; listas no demuestran conformidad. |
| [§150](mandate/01-rust-y-storage.md) | Criterio de aceptación definitivo | Adoptado | A7 / W16 |  |
| [§151](mandate/02-generics.md) | Prohibición de JSON dinámico | Adoptado | A5 / W21 |  |
| [§152](mandate/02-generics.md) | Generic-first design | Adoptado | A5 / W21 |  |
| [§153](mandate/02-generics.md) | Generics frente a associated types | Adoptado | A5 / W21 |  |
| [§154](mandate/02-generics.md) | Argumentos de herramientas | Adoptado | A5 / W21 |  |
| [§155](mandate/02-generics.md) | Validación mediante tipos | Adoptado | A5 / W21 |  |
| [§156](mandate/02-generics.md) | Registro heterogéneo sin destruir tipos | Adoptado | A5 / W21 |  |
| [§157](mandate/02-generics.md) | Deserialización directa | Adoptado | A5 / W21 |  |
| [§158](mandate/02-generics.md) | Payloads opacos | Adaptado | A5 / W21 | No sirve como escape de inputs/outputs tipados. |
| [§159](mandate/02-generics.md) | Serde es un adapter, no una obligación del dominio | Adoptado | A5 / W21 |  |
| [§160](mandate/02-generics.md) | Schemas derivados de tipos | Adoptado | A5 / W21 |  |
| [§161](mandate/02-generics.md) | Aplicación transversal | Adoptado | A5 / W21 |  |
| [§162](mandate/02-generics.md) | Composición tipada de layers | Adoptado | A5 / W12 |  |
| [§163](mandate/02-generics.md) | No convertir generic-first en generic-everything | Adoptado | A5 / W12 |  |
| [§164](mandate/02-generics.md) | Enforcement automático | Adoptado | AGENTS,A5 / W21 |  |
| [§165](mandate/02-generics.md) | Evidencia de aceptación | Adoptado | AGENTS,A5 / W12,W21 |  |
| [§166](mandate/02-generics.md) | Mandato final | Adoptado | AGENTS,A5 / W21 |  |
