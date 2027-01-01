import type * as Servo from "servo-protocol";
import { useEffect, useState } from "react";
import type { Desk } from "../model/desk";

/** The models that there are, for a page that only names them. */
export function useOffers(desk: Desk): Servo.ModelOffers | null {
  const [offers, setOffers] = useState<Servo.ModelOffers | null>(null);
  const isReady = desk.server.state.is === "ready";
  useEffect(() => void (isReady && desk.server.ask("models.list", {}).then(setOffers, () => {})), [desk, isReady]);
  return offers;
}

/** `Haiku 5.5`, or its ID while its name is not known. */
export function modelName(offers: Servo.ModelOffers | null, model: string): string {
  const [provider, ...rest] = model.split("/");
  const id = rest.join("/");
  return offers?.providers.find((it) => it.name === provider)?.models.find((it) => it.id === id)?.display_name ?? (id || model);
}
