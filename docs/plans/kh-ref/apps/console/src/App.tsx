import { authStore } from '@kaihuman/core';
import { NotFound } from '@kaihuman/ui';
import { Route, Router, route } from 'preact-router';
import { DemoBanner } from './components/DemoBanner';
import { DueNotifierWatcher } from './components/DueNotifier';
import { ExtensionAuthBridge } from './components/ExtensionAuthBridge';
import { noticeAfterRoute } from './lib/business/notice';
import { loginRedirectTarget } from './lib/login-redirect';
import { ActionLogViewPage } from './pages/ActionLogViewPage';
import { AuthCli } from './pages/AuthCli';
import { BusinessEnablePage } from './pages/BusinessEnablePage';
import { BusinessPage } from './pages/BusinessPage';
import { CheatsheetPage } from './pages/CheatsheetPage';
import { ClientFormPage } from './pages/ClientFormPage';
import { ClientPage } from './pages/ClientPage';
import { ClientsPage } from './pages/ClientsPage';
import { ContractFormPage } from './pages/ContractFormPage';
import { Dashboard } from './pages/Dashboard';
import { DemoEntry } from './pages/DemoEntry';
import { DocumentPage } from './pages/DocumentPage';
import { DocumentsPage } from './pages/DocumentsPage';
import { DraftPage } from './pages/DraftPage';
import { ExpenseFormPage } from './pages/ExpenseFormPage';
import { ExpensesPage } from './pages/ExpensesPage';
import { ExtensionSuccess } from './pages/ExtensionSuccess';
import { IdeasPage } from './pages/IdeasPage';
import { InvoicesPage } from './pages/InvoicesPage';
import { IssuePage } from './pages/IssuePage';
import { KanbanBoardPage } from './pages/KanbanBoardPage';
import { KnowledgeBasePage } from './pages/KnowledgeBasePage';
import { LogTimePage } from './pages/LogTimePage';
import { Login } from './pages/login';
import { PaymentFormPage } from './pages/PaymentFormPage';
import { PipelinePage } from './pages/PipelinePage';
import { ProjectFormPage } from './pages/ProjectFormPage';
import { QuickIdeaPage } from './pages/QuickIdeaPage';
import { QuickKnowledgePage } from './pages/QuickKnowledgePage';
import { QuickLogPage } from './pages/QuickLogPage';
import { QuickNotePage } from './pages/QuickNotePage';
import { QuickTodoPage } from './pages/QuickTodoPage';
import { SharedPage } from './pages/SharedPage';
import { ShortcutsPage } from './pages/ShortcutsPage';
import { StreamsBoardPage } from './pages/StreamsBoardPage';
import { TasksBoardPage } from './pages/TasksBoardPage';
import { TodoAnalyticsPage } from './pages/TodoAnalyticsPage';
import { WikiPage } from './pages/WikiPage';

// Simple protected route wrapper
const ProtectedRoute = ({ component: Component, ...props }: any) => {
  // Always process OAuth callback first — handles re-auth when a stale token is already in storage.
  // Without this, isAuthenticated would be true from the old token and the new token would be lost.
  // The callback strips the URL and claims the verifier at once, so a re-render cannot redeem twice.
  void authStore.handleCallback().then((signedIn) => {
    if (!signedIn) return;
    const redirectUrl = localStorage.getItem('lifeos_redirect');
    if (redirectUrl && redirectUrl !== '/') {
      localStorage.removeItem('lifeos_redirect');
      setTimeout(() => route(redirectUrl, true), 10);
    }
  });

  if (!authStore.isAuthenticated.value) {
    if (typeof window !== 'undefined' && window.location.pathname !== '/login') {
      // Keep query and fragment: ?repo= and the mail link's #text= would be lost through login.
      const target = loginRedirectTarget(window.location);
      if (target) localStorage.setItem('lifeos_redirect', target);
      const signInError = authStore.signInError.value;
      return (
        <>
          {signInError && (
            <p role="alert" class="p-4 text-center text-[var(--los-fg)]">
              {signInError}
            </p>
          )}
          <Login />
        </>
      );
    }
  }

  // Render directly, no Layout wrapper
  return <Component {...props} />;
};

export const App = () => {
  return (
    <div
      data-theme="dark"
      class="life-os-root h-screen w-screen overflow-hidden bg-[var(--los-bg)] text-[var(--los-fg)] font-mono selection:bg-[var(--los-accent-dim)] selection:text-[var(--los-accent)]"
    >
      <ExtensionAuthBridge />
      <DemoBanner />
      <DueNotifierWatcher />
      <Router onChange={(e) => noticeAfterRoute(e.url)}>
        <Route path="/login" component={Login} />
        <Route path="/demo" component={DemoEntry} />
        <Route path="/auth/cli" component={AuthCli} />
        <ProtectedRoute path="/extension-onboarded" component={ExtensionSuccess} />
        <ProtectedRoute path="/" component={Dashboard} />
        <ProtectedRoute path="/board" component={KanbanBoardPage} />
        <ProtectedRoute path="/stream" component={StreamsBoardPage} />
        <ProtectedRoute path="/streams" component={StreamsBoardPage} />
        <ProtectedRoute path="/tasks" component={TasksBoardPage} />
        <ProtectedRoute path="/analytics" component={TodoAnalyticsPage} />
        <ProtectedRoute path="/action-log" component={ActionLogViewPage} />
        <ProtectedRoute path="/quick-todo" component={QuickTodoPage} />
        <ProtectedRoute path="/quick-note" component={QuickNotePage} />
        <ProtectedRoute path="/quick-knowledge" component={QuickKnowledgePage} />
        <ProtectedRoute path="/quick-log" component={QuickLogPage} />
        <ProtectedRoute path="/quick-idea" component={QuickIdeaPage} />
        <ProtectedRoute path="/ideas" component={IdeasPage} />
        <ProtectedRoute path="/shortcuts" component={ShortcutsPage} />
        <ProtectedRoute path="/cheatsheet" component={CheatsheetPage} />
        <ProtectedRoute path="/knowledge" component={KnowledgeBasePage} />
        <ProtectedRoute path="/wiki" component={WikiPage} />
        <ProtectedRoute path="/business" component={BusinessPage} />
        <ProtectedRoute path="/clients" component={ClientsPage} />
        <ProtectedRoute path="/clients/new" component={ClientFormPage} />
        <ProtectedRoute path="/clients/:slug" component={ClientPage} />
        <ProtectedRoute path="/clients/:slug/projects/new" component={ProjectFormPage} />
        <ProtectedRoute path="/clients/:slug/contracts/new" component={ContractFormPage} />
        <ProtectedRoute path="/clients/:slug/contracts/:id" component={ContractFormPage} />
        <ProtectedRoute path="/business/pipeline" component={PipelinePage} />
        <ProtectedRoute path="/business/invoices" component={InvoicesPage} />
        <ProtectedRoute path="/business/documents" component={DocumentsPage} />
        <ProtectedRoute path="/business/documents/:slug" component={DocumentPage} />
        <ProtectedRoute path="/business/shared" component={SharedPage} />
        <ProtectedRoute path="/business/enable" component={BusinessEnablePage} />
        <ProtectedRoute path="/business/time/new" component={LogTimePage} />
        <ProtectedRoute path="/business/payments/new" component={PaymentFormPage} />
        <ProtectedRoute path="/business/expenses" component={ExpensesPage} />
        <ProtectedRoute path="/business/expenses/new" component={ExpenseFormPage} />
        <ProtectedRoute path="/business/expenses/:id" component={ExpenseFormPage} />
        <ProtectedRoute path="/business/drafts/new" component={DraftPage} />
        <ProtectedRoute path="/business/drafts/:id" component={DraftPage} />
        <ProtectedRoute path="/business/drafts/:id/issue" component={IssuePage} />
        <ProtectedRoute path="/files" component={Dashboard} />
        <ProtectedRoute path="/files/:rest*" component={Dashboard} />
        <ProtectedRoute path="/new" component={Dashboard} />
        <Route default component={NotFound} />
        {/* Editor and Settings are now tiles within Dashboard/MainApp if needed, or we can keep them accessbile via URL if desired, but User said "MainApp should use whole view port" */}
      </Router>
    </div>
  );
};
