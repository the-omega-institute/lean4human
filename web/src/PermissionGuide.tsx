import { useState } from 'react'
import type { Locale } from './locale'
import { messages } from './messages'
import './permissionGuide.css'

const matrixActions = ['publicRead', 'internalRead', 'internalCreate', 'draftRead', 'draftEdit', 'publish', 'policyEdit'] as const
type MatrixAction = typeof matrixActions[number]

// Examples of the shipped defaults. A stored action override can change these results.
const publicRead: MatrixAction[] = ['publicRead']
const viewer: MatrixAction[] = [...publicRead, 'internalRead']
const member: MatrixAction[] = [...viewer, 'internalCreate']
const admin: MatrixAction[] = [...member, 'draftRead', 'draftEdit', 'publish']
const webAdmin: MatrixAction[] = [...admin, 'policyEdit']
const roleExamples: { subject: string; web?: MatrixAction[]; api?: MatrixAction[] }[] = [
  { subject: 'guest', web: publicRead },
  { subject: 'outside', web: publicRead, api: publicRead },
  { subject: 'otherAdmin', web: publicRead, api: publicRead },
  { subject: 'viewer', web: viewer, api: viewer },
  { subject: 'member', web: member, api: member },
  { subject: 'admin', web: webAdmin, api: admin },
  { subject: 'ownOrg', api: admin },
  { subject: 'signedOrg', api: viewer },
  { subject: 'otherOrg', api: publicRead },
  { subject: 'orgServiceAccount', api: publicRead },
  { subject: 'demoted', web: member, api: member },
  { subject: 'revoked', web: publicRead, api: publicRead },
]

function RoleMatrix({ copy }: { copy: Record<string, string> }) {
  const [action, setAction] = useState<MatrixAction>('draftRead')
  function decision(allowed?: MatrixAction[]) {
    if (!allowed) return copy.matrixNA
    return allowed.includes(action) ? copy.matrixAllow : copy.matrixDeny
  }
  return <section className="guide-examples" aria-labelledby="role-matrix-title">
    <h3 id="role-matrix-title">{copy.matrixTitle}</h3>
    <p>{copy.matrixOrigin}</p>
    <p>{copy.matrixAssumptions}</p>
    <label className="matrix-action">{copy.matrixChoose}
      <select value={action} onChange={event => setAction(event.currentTarget.value as MatrixAction)}>
        {matrixActions.map(id => <option key={id} value={id}>{copy['matrix.action.' + id]}</option>)}
      </select>
    </label>
    <table className="role-matrix">
      <caption>{copy['matrix.action.' + action]}</caption>
      <thead><tr><th scope="col">{copy.matrixSubject}</th><th scope="col">{copy.matrixBrowser}</th><th scope="col">{copy.matrixAPI}</th></tr></thead>
      <tbody>{roleExamples.map(row => <tr key={row.subject}><th scope="row">{copy['matrix.subject.' + row.subject]}</th>
        <td>{decision(row.web)}</td><td>{decision(row.api)}</td></tr>)}</tbody>
    </table>
    <p>{copy['matrix.note.' + action]}</p>
    <p>{copy.matrixKeys}</p>
    <p>{copy.matrixSAObserved}</p>
  </section>
}

export function PermissionGuide({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'permissionGuide')
  return <section className="permission-guide" aria-labelledby="permission-guide">
    <header><h2 id="permission-guide" tabIndex={-1}>{copy.title}</h2>
      <p>{copy.example} · <strong>{copy.exampleAction}</strong></p></header>
    <div className="guide-paths">
      <section><h3>{copy.configure}</h3>
        <pre aria-hidden="true">{`Browser session
  |
  +-- org admin --> edit policy
  \`-- other role -> deny edit

Personal Key --> user subject
Org Key -------> org subject
Org-owned Service Account
  +-- owner_user_id = org ID
  \`-- signed sub = account ID`}</pre>
        <p>{copy.configureText}</p>
        <p>{copy.set}</p>
      </section>
      <section><h3>{copy.invoke}</h3>
        <pre aria-hidden="true">{`Key / OAuth access token
   |
   v
 NyxID -- deny scope --> stop
   |
   v
 signed identity    session
          |            |
          +-----+------+
                v
               App
                |
                +-- org role
                +-- claims *
                \`-- resource
                       |
                       v
                  allow / deny`}</pre>
        <p>{copy.gateway}</p><p>{copy.checks}</p><p>{copy.identity}</p>
      </section>
    </div>
    <RoleMatrix copy={copy} />
    <section className="guide-alternatives">
      <h3>{copy.paths}</h3>
      <p>{copy.pathsIntro}</p>
      <pre aria-hidden="true">{`Agent claim alternatives
  |
  +-- editors AND draft.write
  |
  OR
  |
  \`-- on-call AND release.approve`}</pre>
      <p>{copy.pathsAccessible}</p>
      <dl className="guide-results">
        <div><dt>{copy.pairPass}</dt><dd>{copy.pairPassResult}</dd></div>
        <div><dt>{copy.pairDeny}</dt><dd>{copy.pairDenyResult}</dd></div>
        <div><dt>{copy.webCase}</dt><dd>{copy.webResult}</dd></div>
      </dl>
    </section>
    <section className="guide-examples"><h3>{copy.automation}</h3>
      <pre aria-hidden="true">{`Public index -> public GET
Draft QA -----> problem.read
Translation --> problem.edit
Publish job --> problem.publish
Proof replay -> proof.review
Site deploy --> chrono-cd

Same private draft
  +-- Org Key ---> 200
  \`-- General SA -> 401`}</pre>
      <dl className="guide-results">{['indexer','qa','translation','scheduled','replay','deployment'].map(task => <div key={task}>
        <dt>{copy[task + 'Task']}</dt><dd>{copy[task + 'Access']}</dd>
      </div>)}</dl>
      <p>{copy.scopeAndDelegation}</p>
      <dl className="guide-results">
        <div><dt>{copy.workloadSATask}</dt><dd>{copy.workloadSAScope}</dd></div>
        <div><dt>{copy.workloadSALifecycleTask}</dt><dd>{copy.workloadSALifecycle}</dd></div>
      </dl>
    </section>
    <section className="guide-examples"><h3>{copy.compare}</h3>
      <dl className="guide-results">{['your','colleague','org','serviceAccount','rotation','foreign','revoked'].map(kind => <div key={kind}>
        <dt>{copy[kind + 'Key']}</dt><dd>{copy[kind + 'Result']}</dd>
      </div>)}</dl>
    </section>
  </section>
}
