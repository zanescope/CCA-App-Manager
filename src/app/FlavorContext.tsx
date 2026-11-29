import { createContext, useContext } from "react";

export interface Flavor {
  id: string;
  displayName: string;
}

export const communityFlavor: Readonly<Flavor> = { id: "community", displayName: "CCA-App-Manager" };
export const FlavorContext = createContext<Readonly<Flavor>>(communityFlavor);
export const useFlavor = () => useContext(FlavorContext);

