import { profileCard, readmeBadge } from "@traction/ui/profile-svg";
import { readProfile, seconds } from "./profile";

export async function profileEmbed(handle: string, kind: "card" | "badge") {
  const headers = { "Cache-Control": "no-store" };
  const profile = await readProfile(handle);
  if (!profile) return new Response("Profile not found", { status: 404, headers });

  const embed = {
    handle: profile.handle,
    url: profile.profile_url,
    logged: seconds.format(profile.totals.human_active_sec),
    projects: profile.projects.map((project) => ({
      name: project.project_name,
      logged: seconds.format(project.human_active_sec),
    })),
  };
  return new Response(kind === "card" ? profileCard(embed) : readmeBadge(embed), {
    headers: {
      ...headers,
      "Content-Type": "image/svg+xml; charset=utf-8",
      "Content-Security-Policy": "default-src 'none'; base-uri 'none'; frame-ancestors 'none'",
      "X-Content-Type-Options": "nosniff",
    },
  });
}
