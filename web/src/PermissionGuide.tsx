import { useState } from 'react'
import { ArrowLeft } from 'lucide-react'
import { pageHref } from './locale'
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
    <h2 id="role-matrix-title">{copy.matrixTitle}</h2>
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

function ScenarioRecipes({ copy, examples }: { copy: Record<string, string>; examples: readonly string[] }) {
  const [selected, setSelected] = useState(examples[0])
  return <section className="guide-recipes" aria-labelledby="recipe-heading">
    <h2 id="recipe-heading">{copy.recipeHeading}</h2>
    <label>{copy.recipeChoose}
      <select value={selected} onChange={event => setSelected(event.currentTarget.value)}>
        {examples.map(id => <option key={id} value={id}>{copy['recipe.' + id + '.title']}</option>)}
      </select>
    </label>
    <dl className="guide-results">
      {['identity', 'policy', 'check'].map(step => <div key={step}>
        <dt>{copy['recipe.' + step]}</dt>
        <dd>{copy['recipe.' + selected + '.' + step]}</dd>
      </div>)}
    </dl>
  </section>
}

export function PermissionGuide({ locale }: { locale: Locale }) {
  const copy = messages(locale, 'permissionGuide')
  return <main className="shell permissions permission-guide" aria-labelledby="permission-guide">
    <a className="back-link" href={pageHref(locale, 'admin')}><ArrowLeft size={15} aria-hidden="true" />{messages(locale, 'permissions').title}</a>
    <header><h1 id="permission-guide" tabIndex={-1}>{copy.title}</h1></header>
    <ScenarioRecipes copy={copy} examples={[
      'indexer', 'qa', 'translation', 'scheduled', 'replay', 'deployment', 'orgKey', 'orgMonitor',
      'memberThread', 'pairedThread', 'browserModeration',
    ]} />
    <div className="guide-paths">
      <section><h2>{copy.configure}</h2>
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
      <section><h2>{copy.invoke}</h2>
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
      <h2>{copy.paths}</h2>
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
    <section className="guide-examples"><h2>{copy.automation}</h2>
      <pre aria-hidden="true">{`Public index -> public GET
Draft QA -----> problem.read
Translation --> problem.edit
Publish job --> problem.publish
Proof replay -> proof.review
Site deploy --> chrono-cd

Same private draft
  +-- Org Key ---> 200
  \`-- General SA -> 401`}</pre>
    </section>
    <section className="guide-examples"><h2>{copy.compare}</h2>
      <dl className="guide-results">{['your','colleague','org','serviceAccount','rotation','foreign','revoked'].map(kind => <div key={kind}>
        <dt>{copy[kind + 'Key']}</dt><dd>{copy[kind + 'Result']}</dd>
      </div>)}</dl>
    </section>
  </main>
}
