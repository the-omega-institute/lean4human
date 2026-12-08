# Deploy your app

**English** · [简体中文](deployment.zh.md)

Use the repository you created from the template. Commit your defaults to the branch you intend to publish. [Quickstart](quickstart.md)

## Publish the web and API images

In your repository, open **Actions → Publish Nyx app → Run workflow** and select the branch. Fill in `project` and `app`. Leave `org_id` blank for a personal app. For an organization app, enter its NyxID organization UUID and use a NyxID account with the organization admin role.

Open the successful run’s **Summary**. Run its first command block to sign in with the NyxID CLI and download that run’s `app.json` and `images.patch.json` with `gh`. You can also get both files from the run’s **Artifacts**. If the GHCR packages are private, give chrono-cd pull access to both images before creating the app. [CLI setup and private packages](../infra/chrono-cd/README.md#first-deployment)

## Create or update the deployment

- **First deployment.** Run the Summary’s create command (**首次创建**). It sends the full `app.json` with `PUT` and `If-Match:0`. The manifest requests managed MongoDB. chrono-cd creates the project with its first app.
- **Existing app.** Run **Publish Nyx app** with the same `project`, `app` and `org_id`. In the new run’s Summary, use the image and replica update command. It sends `images.patch.json` with `PATCH` to set the two service images and request two web replicas and three API replicas. [Updates and rollback](../infra/chrono-cd/README.md#updates-and-recovery)

## Verify the running app

Open the `url` from the create or update response. Run the Summary’s status command and check for `phase: ready`, two ready web replicas and three ready API replicas and `route.serving: true`. Compare the running image digests in `pods[].app_container.image_id` with `images.patch.json`. Open `/api/app` on the same origin and check the published `name`, `layout` and `theme`.

## Deploy on merge

After the first deployment, configure `CD_PROJECT`, `CD_APP` and, for an organization app, `CD_ORG` to match the existing destination. Set `CHRONO_CD_API_KEY` in the GitHub `production` environment. When release inputs change on the default branch, Actions publishes and verifies both images. Open **Deployments → production → View deployment** or find the verified URL, generation and revision in the run’s **Summary**. [Branch rules and scoped credential setup](../infra/chrono-cd/README.md#enable-continuous-deployment)
