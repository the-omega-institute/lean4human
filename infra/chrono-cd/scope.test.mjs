import { test } from 'node:test';
import assert from 'node:assert/strict';
import { imageSpecs, deploymentTarget } from './release.mjs';
import { scopeInputs } from './scope.mjs';

const opts = { repository: 'owner/repo', project: 'studio', app: 'sample', org: '' };
const target = deploymentTarget(opts);
const org = '12345678-1234-4000-8000-000000000001';
const base = '/api/v1/projects/{project}/apps/{app}';
const endpoints = [{ endpoint_id: 'read', path: base, method: 'GET' },
  { endpoint_id: 'put', path: base, method: 'PUT' },
  { endpoint_id: 'status', path: base + '/status', method: 'GET' }];
const service = { service_slug: 'chrono-cd', operations: endpoints };
const spec = imageSpecs(target, { web: 'sha256:' + 'a'.repeat(64), api: 'sha256:' + 'b'.repeat(64) }).create;
const current = { name: opts.app, project: opts.project, owner_type: 'person', owner: 'person-id', generation: 1, spec };

test('scope restricts paths and query and fixes every non-image field in the live update', () => {
  const view = structuredClone(current);
  delete view.spec.services['sample-web'].replicas;
  const webPolicy = { min_replicas: 2, max_replicas: 6, cpu_utilization: 65 };
  view.spec.services['sample-web'].autoscaling = webPolicy;
  delete view.spec.services['sample-api'].replicas;
  view.spec.services['sample-api'].autoscaling = { min_replicas: 1, max_replicas: 3, cpu_utilization: 65 };
  view.spec.services['sample-api'].resources = { cpu_request: '125m', cpu_limit: '500m' };
  view.spec.services['sample-web'].image_digest = 'read-only';
  view.spec.services['sample-api'].env = { CUSTOM: 'keep' };
  view.spec.services.worker = { image: 'ghcr.io/other/worker:current', port: 8080, image_digest: 'read-only' };
  const inputs = scopeInputs(opts, view, [service]);
  assert.deepEqual(Object.keys(inputs).sort(), ['put', 'read', 'status']);
  for (const input of Object.values(inputs)) {
    assert.deepEqual(input.path, { project: { type: 'exact', value: 'studio' }, app: { type: 'exact', value: 'sample' } });
    assert.deepEqual(input.query, {});
  }
  assert.equal(inputs.read.body, undefined);
  assert.equal(inputs.status.body, undefined);
  const services = inputs.put.body.properties.services;
  assert.deepEqual(services.required.sort(), ['sample-api', 'sample-web', 'worker']);
  assert.deepEqual(services.properties.worker, { type: 'exact', value: { image: 'ghcr.io/other/worker:current', port: 8080 } });
  assert.deepEqual(services.properties['sample-api'].properties.env, { type: 'exact', value: { CUSTOM: 'keep' } });
  assert.equal(services.properties['sample-web'].properties.replicas, undefined);
  assert.deepEqual(services.properties['sample-web'].properties.autoscaling, { type: 'exact', value: webPolicy });
  assert.equal(services.properties['sample-api'].properties.replicas, undefined);
  assert.deepEqual(services.properties['sample-api'].properties.autoscaling,
    { type: 'exact', value: { min_replicas: 1, max_replicas: 3, cpu_utilization: 65 } });
  assert.deepEqual(services.properties['sample-api'].properties.resources,
    { type: 'exact', value: { cpu_request: '125m', cpu_limit: '500m' } });
  assert.equal(services.properties['sample-web'].properties.image.type, 'string');
  assert.equal(services.properties['sample-web'].properties.image_digest, undefined);
});

test('organization scope requires its own org_id query and honors the selected owner', () => {
  const owned = { ...current, owner_type: 'org', owner: org };
  const input = scopeInputs({ ...opts, org }, owned, [service]);
  assert.deepEqual(input.put.body.properties.services.properties['sample-api'].properties.env,
    { type: 'exact', value: { NYXID_ORG_ID: org, MONGODB_MAX_POOL_SIZE: '8' } });
  assert.deepEqual(input.put.query, { org_id: { required: true, rule: { type: 'exact', value: org } } });
  assert.throws(() => scopeInputs(opts, owned, [service]));
  assert.throws(() => scopeInputs({ ...opts, org }, current, [service]));
});

test('scope rejects other packages, targets, services and ambiguous or missing operations', () => {
  const other = structuredClone(current);
  other.spec.services['sample-api'].image = 'ghcr.io/other/api:wrong';
  assert.throws(() => scopeInputs(opts, other, [service]));
  assert.throws(() => scopeInputs(opts, { ...current, name: 'different' }, [service]));
  for (const operations of [[], [{ ...service, service_slug: 'other' }], [service, service],
    [{ ...service, operations: endpoints.slice(0, 2) }], [{ ...service, operations: [...endpoints, endpoints[0]] }]]) {
    assert.throws(() => scopeInputs(opts, current, operations));
  }
});

test('first create uses exactly the registered template request and binds organization in the body', () => {
  const orgOpts = { ...opts, org };
  const orgSpec = structuredClone(spec);
  orgSpec.target_org_id = org;
  orgSpec.services['sample-api'].env.NYXID_ORG_ID = org;
  const input = scopeInputs(orgOpts, orgSpec, [service]);
  assert.deepEqual(input.put.body.properties.target_org_id, { type: 'exact', value: org });
  assert.throws(() => scopeInputs(opts, orgSpec, [service]));
  assert.throws(() => scopeInputs(orgOpts, { ...orgSpec, registry_credential: {} }, [service]));
});
