//! Developer-only experiment: stable Norte transport, experimental SDK views.
//! The Python launcher owns a loopback peer and supplies a clean environment.
use std::{error::Error, sync::Arc, time::Duration};

use futures_util::StreamExt;
use norte::{
    Message, Model, ModelRequest, StreamEvent,
    otel::{OtelConfig, OtelTransport, SCOPE, Telemetry, semconv::metrics::HTTP_REQUEST_DURATION},
};
use opentelemetry::{global::BoxedTracer, metrics::MeterProvider, trace::noop::NoopTracer};
use opentelemetry_sdk::{
    Resource,
    metrics::{
        Aggregation, InMemoryMetricExporter, PeriodicReader, SdkMeterProvider, Stream,
        data::{AggregatedMetrics, MetricData},
    },
};

use super::{OpenAiChat, ProviderConfig, open, open_with};

type Check<T = ()> = Result<T, Box<dyn Error>>;

fn fixture() -> Check<ProviderConfig> {
    let port: u16 = std::env::var("NORTH_WITNESS_PORT")?.parse()?;
    if std::env::var("NORTH_PROVIDER_WITNESS")? != "north-ci-provider-fixture-only" {
        return Err("expected the local witness credential".into());
    }
    Ok(serde_json::from_str(&format!(
        r#"{{"provider":"fixture","model":"private-model","route":"chat/completions",
        "base_url":"http://127.0.0.1:{port}/","credential_env":"NORTH_PROVIDER_WITNESS",
        "selection":{{"mode":"explicit"}}}}"#
    ))?)
}

fn meter_provider(sink: &InMemoryMetricExporter) -> SdkMeterProvider {
    let reader = PeriodicReader::builder(sink.clone())
        .with_interval(Duration::from_secs(120))
        .build();
    SdkMeterProvider::builder()
        .with_resource(Resource::builder_empty().build())
        .with_reader(reader)
        .with_view(|instrument| {
            let view = if instrument.name() == HTTP_REQUEST_DURATION
                && instrument.unit() == "s"
                && instrument.scope().name() == SCOPE
            {
                Stream::builder().with_allowed_attribute_keys([])
            } else {
                Stream::builder().with_aggregation(Aggregation::Drop)
            };
            // Returning None would silently enable the SDK's default attributes.
            let stream = view.build();
            assert!(stream.is_ok(), "invalid fixed experimental metric view");
            stream.ok()
        })
        .build()
}

async fn observe(binding: &OpenAiChat) -> Check<Vec<StreamEvent>> {
    let request = ModelRequest::new(
        binding.reference().clone(),
        vec![Message::user("private prompt")],
    );
    let mut stream = binding.stream(request).await?;
    let mut events = Vec::new();
    while let Some(next) = stream.next().await {
        if events.len() >= 32 {
            return Err("unexpected fixture length".into());
        }
        events.push(next?);
    }
    assert!(
        events
            .iter()
            .any(|event| matches!(event, StreamEvent::Finish(_)))
    );
    Ok(events)
}

fn check_output(sink: &InMemoryMetricExporter) -> Check {
    let batches = sink.get_finished_metrics()?;
    assert_eq!(batches.len(), 1);
    for batch in batches {
        assert!(batch.resource().is_empty());
        assert_eq!(batch.scope_metrics().count(), 1);
        for group in batch.scope_metrics() {
            assert_eq!(group.scope().name(), SCOPE);
            assert_eq!(group.scope().attributes().count(), 0);
            assert_eq!(group.metrics().count(), 1);
            for metric in group.metrics() {
                assert_eq!(metric.name(), HTTP_REQUEST_DURATION);
                assert_eq!(metric.unit(), "s");
                let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
                    return Err("expected a logical HTTP duration histogram".into());
                };
                assert_eq!(histogram.data_points().count(), 1);
                for point in histogram.data_points() {
                    assert_eq!(point.attributes().count(), 0);
                    assert_eq!(point.exemplars().count(), 0);
                    assert_eq!(point.count(), 1);
                    assert!(point.sum().is_finite() && point.sum() >= 0.0);
                }
            }
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "run python3 tests/first_inference.py --experimental-http-metrics"]
async fn same_binding_without_export() -> Check {
    let baseline = open(fixture()?)?;
    let expected = observe(&baseline).await?;
    let sink = InMemoryMetricExporter::default();
    let provider = meter_provider(&sink);
    let telemetry = Telemetry::new(
        BoxedTracer::new(Box::new(NoopTracer::new())),
        &provider.meter(SCOPE),
        OtelConfig::new(),
    );
    let wrapped = open_with(fixture()?, move |transport| {
        Arc::new(OtelTransport::new(transport, telemetry))
    })?;
    let actual = observe(&wrapped).await?;
    assert!(actual == expected, "instrumentation changed the SDK stream");
    provider.force_flush()?;
    let result = check_output(&sink);
    provider.shutdown()?;
    result
}
