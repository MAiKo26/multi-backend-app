import {CustomError} from "./custom-error.ts";

export function getRouteParam(
  params: Record<string, string | string[] | undefined>,
  name: string
): string {
  const value = params[name];
  if (typeof value !== "string") {
    throw new CustomError(`Invalid route parameter: ${name}`, 400);
  }
  return value;
}
