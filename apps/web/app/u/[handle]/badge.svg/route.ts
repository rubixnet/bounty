import { profileEmbed } from "../embed";

export const dynamic = "force-dynamic";

export async function GET(_request: Request, { params }: { params: Promise<{ handle: string }> }) {
  return profileEmbed((await params).handle, "badge");
}
