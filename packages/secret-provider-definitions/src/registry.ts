import { makeSecretProviderDefinitionRegistry } from "@devbench/secret-provider-core/shared/definition";
import * as OnePassword from "@devbench/secret-provider-onepassword/shared/definition";

export const builtInSecretProviderDefinitions = makeSecretProviderDefinitionRegistry([
  OnePassword.definition,
]);
