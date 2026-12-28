/** The app's one provider-draft saver, shared by the composer and the page. */
import { deleteEmailDraft, saveEmailDraft } from './api';
import { createProviderSaver } from './providerDrafts';

export const providerSaver = createProviderSaver({ save: saveEmailDraft, remove: deleteEmailDraft });
