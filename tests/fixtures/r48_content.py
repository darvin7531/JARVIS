"""Only public rows rendered in one message belong to its delivery receipt."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0,str(Path(__file__).parent.resolve()))
import r47_content as fixture
import telegram_content as content


class Included(unittest.TestCase):
    setUp = fixture.Content.setUp
    add = fixture.Content.add

    def preview(self,marker,end,expected,details=True):
        included = []
        cursor,text = content.notice(self.db,marker,details,included=included)
        self.assertEqual(cursor,end)
        self.assertEqual(included,expected)
        return text

    def test_same_second_urgent_and_digest(self):
        self.add('Deleted','Gone')
        self.db.execute('DELETE FROM chats')
        self.add('Read','Seen')
        self.db.execute('UPDATE watch_notices SET unread=0')
        urgent = self.add('Orion','Urgent')
        first = self.add('Сводка · Orion','First')
        second = self.add('Сводка · Orion','Second')
        last = self.add('Сводка · Lyra','Third')
        later = self.add('Сводка · Draco','Next',43)
        self.assertEqual(self.preview(0,later,[],False),content.NOTICE)
        text = self.preview(0,urgent,[urgent])
        self.assertIn('Urgent',text)
        self.assertNotRegex(text,'Gone|Seen|First|Сводка')
        text = self.preview(urgent,last,[first,second,last])
        for value in ('Сводка · Orion','First','Second','Lyra','Third'):
            self.assertIn(value,text)
        self.assertNotRegex(text,'Urgent|Draco|Next')
        self.assertIn('Next',self.preview(last,later,[later]))

    def test_page_break_and_local_fallback(self):
        first = self.add('Orion','Я'*5000)
        second = self.add('Lyra','Next')
        local = self.add('Private','Hidden',source='local:initiative')
        self.assertNotIn('Next',self.preview(0,first,[first]))
        self.assertIn('Next',self.preview(first,second,[second]))
        self.assertEqual(self.preview(second,local,[]),content.NOTICE)
        self.assertIsNone(self.preview(local,local,[]))


if __name__=='__main__':
    unittest.main()
