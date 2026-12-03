/**
 * COUCHE 2 — Le vocabulaire interne du harness.
 *
 * Chaque provider (Ollama, OpenAI-compatible, mock) parle un dialecte different.
 * Le harness, lui, ne connait QUE ces types. Toute la traduction se fait dans
 * `src/core/providers/*` ; rien au-dessus ne sait d'ou vient le texte.
 *
 * Regle d'or : si un type d'ici fuit une notion propre a un provider
 * (ex: `prompt_eval_count`, `choices[0].delta`), c'est un bug de conception.
 */

export type Role = 'system' | 'user' | 'assistant' | 'tool';

/**
 * Un appel d'outil tel que produit par le modele.
 * `argsJson` reste du TEXTE brut : les modeles emettent parfois du JSON casse,
 * et on veut pouvoir le reparer ou renvoyer l'erreur au modele plutot que crasher.
 */
export type ToolCall = {
  id: string;
  name: string;
  argsJson: string;
};

export type AssistantMessage = {
  role: 'assistant';
  content: string;
  /** Bloc de reflexion ("thinking") si le modele en expose un. */
  reasoning?: string;
  toolCalls?: ToolCall[];
};

/**
 * Resultat d'outil renvoye au modele.
 * `toolCallId` est le lien obligatoire avec l'assistant message qui l'a demande :
 * sans lui, la plupart des APIs rejettent la conversation.
 */
export type ToolMessage = {
  role: 'tool';
  toolCallId: string;
  name: string;
  content: string;
  isError?: boolean;
};

export type Message =
  | { role: 'system'; content: string }
  | { role: 'user'; content: string }
  | AssistantMessage
  | ToolMessage;

export type Usage = {
  inputTokens: number;
  outputTokens: number;
};

export type StopReason =
  | 'stop'
  | 'length'
  | 'tool_calls'
  | 'aborted'
  | 'unknown';

/**
 * Le flux normalise. Un provider = un generateur de ces evenements.
 *
 * Les tool calls arrivent en morceaux (start / delta / end) car c'est la realite
 * du streaming : les arguments JSON sont emis token par token. Le harness les
 * reassemble avec `createAccumulator()`.
 */
export type ProviderEvent =
  | { type: 'text'; delta: string }
  | { type: 'reasoning'; delta: string }
  | { type: 'tool_call_start'; index: number; id: string; name: string }
  | { type: 'tool_call_delta'; index: number; argsDelta: string }
  | { type: 'tool_call_end'; index: number }
  | { type: 'usage'; usage: Usage }
  | { type: 'done'; stopReason: StopReason };

/** Schema JSON d'un outil, au format attendu par les deux APIs. */
export type ToolSpec = {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
};

export type ChatRequest = {
  model: string;
  messages: Message[];
  tools?: ToolSpec[];
  temperature?: number;
  maxOutputTokens?: number;
  signal?: AbortSignal;
};

/** Le contrat que tout provider doit remplir. C'est LA couche d'abstraction. */
export type Provider = {
  id: string;
  defaultModel: string;
  chat(req: ChatRequest): AsyncGenerator<ProviderEvent, void, void>;
  listModels?(): Promise<string[]>;
};
